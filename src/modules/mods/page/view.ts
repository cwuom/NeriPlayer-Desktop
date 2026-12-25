// 一个打开着的页面：载入、点击、翻页、改控件，和脚本随时送来的新内容。
// 看得见的时候脚本一直留着，离开以后闲置一会儿就关掉；回来时脚本已经不在了就重新载入
import { shallowRef, watch } from 'vue'
import { toModFailure, type ModFailure } from '../failure'
import { isFields, numberOf, textOf, type Fields } from '../read'
import type { ModPageTarget } from '../types'
import { PageEdits, type PageEdit } from './edits'
import { BlockFields, objectsOf } from './fields'
import type { PageFrames } from './frames'
import type { PageBlock, PageButton, PagedBlock, PagePaging, PageValue } from './model'
import type { BlockReader } from './reader'
import { changeEvery, everyBlock, findBlock, isHolder, isPaged, keysBeside, replaceBlock, withInside } from './tree'
import { isValueBlock, shownOf, withValue } from './values'

const LOAD_MS = 60_000
const CONTENT_WAIT_MS = 2_000
const REDRAW_WAIT_MS = 300
const UPDATE_INTERVAL_MS = 50
/** 看不见的页面过两分钟脚本就可能被关掉，回来时直接重新载入 */
const STALE_AFTER_MS = 110_000
const MAX_ACTIONS = 12
const MAX_LISTED = 10_000
const MAX_NOTES = 50

/** `ready` 表示脚本给过内容了，给过空的也算。`error` 是这一次没能载入的原因，之前的内容还留着 */
export interface PageState {
  title: string
  blocks: PageBlock[]
  actions: PageButton[]
  ready: boolean
  loading: boolean
  error: ModFailure | null
  /** 点了还没做完的动作 */
  running: ReadonlySet<number>
  /** 脚本要求关掉这一页，`answer` 是这时交出来的结果 */
  finished: boolean
  answer: unknown
  /** 整页换过以后变大 */
  revision: number
}

/** 页面要用到的后端和内容读取，都已经认准了是哪一个模组 */
export interface PageHost {
  call: (method: string, input: Fields, options: { timeoutMs: number, waiting: boolean }) => Promise<unknown>
  tap: (method: string, input: Fields) => Promise<unknown>
  tell: (name: string, input: Fields) => void
  /** 模组已经不在时是 null */
  reader: (taken: Iterable<string>, note: (message: string) => void) => Promise<BlockReader | null>
  log: (message: string) => void
}

const sleep = (ms: number): Promise<void> => new Promise(resolve => { setTimeout(resolve, ms) })
const isGone = (answer: unknown): boolean => isFields(answer) && answer.gone !== undefined
const revisionOf = (input: Fields): number => numberOf(input.revision) ?? 0

/** 排着队一件一件做 */
export class Serial {
  private last: Promise<unknown> = Promise.resolve()

  run<T>(job: () => T | Promise<T>): Promise<T> {
    const next = this.last.then(job)
    this.last = next.catch(() => undefined)
    return next
  }
}

export class ModPageView {
  readonly state = shallowRef<PageState>({
    title: '', blocks: [], actions: [], ready: false, loading: false, error: null, running: new Set(), finished: false, answer: null, revision: 0,
  })

  private readonly applying = new Serial()
  private readonly turning = new Serial()
  private readonly told = new Set<string>()
  private readonly edits = new PageEdits()
  private appliedAt = 0
  private shown = true
  private hiddenAt = 0
  private expired = false
  private closed = false

  constructor(
    readonly number: number, private readonly target: ModPageTarget, title: string,
    private readonly host: PageHost, private readonly frames: PageFrames | null = null,
  ) {
    this.patch({ title })
  }

  private patch(change: Partial<PageState>): void {
    this.state.value = { ...this.state.value, ...change }
  }

  private message(more: Fields = {}): Fields {
    return { view: this.number, revision: this.state.value.revision, ...more }
  }

  /** 首页是跟着应用一起打开的，没有人在等 */
  private call(method: string, more: Fields): Promise<unknown> {
    return this.host.call(method, this.message(more), { timeoutMs: LOAD_MS, waiting: !this.frames })
  }

  /** 打开、刷新和重试都是它。失败时写进 `error`，不抛出 */
  async load(): Promise<void> {
    const asked = this.shown
    this.expired = false
    this.frames?.begin()
    this.patch({ loading: true, error: null })
    try {
      const answer = await this.call('page.load', { page: this.target.page, params: this.target.params, shown: asked })
      if (isFields(answer)) await this.show(answer)
      this.patch({ ready: true })
    } catch (error) {
      const failure = toModFailure(error)
      if (this.frames) this.note(failure.message)
      this.patch({ error: failure })
    }
    this.patch({ loading: false })
    // 脚本还在启动时说过的“看不见了”它没有收到，新建好的页面只知道载入时的样子
    if (!asked || !this.shown) this.tellShown()
  }

  private tellShown(): void {
    this.host.tell('page.shown', this.message({ shown: this.shown }))
  }

  /** 先画上次最后的样子，不等脚本启动 */
  async restore(): Promise<void> {
    const saved = this.frames?.read()
    const reader = saved && await this.reader()
    if (!saved || !reader) return
    const blocks = reader.blocks(saved.blocks)
    if (blocks.length && !this.state.value.ready) this.patch({ title: this.titleIn(saved), blocks, ready: true })
  }

  private titleIn(saved: { title?: unknown }): string {
    return textOf(saved.title)?.trim() || this.state.value.title
  }

  dismissError(): void {
    this.patch({ error: null })
  }

  /** 用户点了一下。同一个动作还没做完时不重复做；脚本没能做成时抛出 */
  async press(run: number, value?: unknown): Promise<void> {
    if (this.state.value.running.has(run)) return
    this.patch({ running: new Set([...this.state.value.running, run]) })
    try {
      await this.send(run, value)
    } finally {
      this.patch({ running: new Set([...this.state.value.running].filter(one => one !== run)) })
    }
  }

  /** 用户改了一个控件，马上显示新的值。随后用 `settle` 告诉脚本，打字时可以等停下来再说 */
  edit(key: string, value: PageValue): PageEdit | null {
    const block = this.find(key)
    if (!block || !isValueBlock(block)) return null
    const edit = this.edits.begin(block, value)
    this.put(key, edit.value)
    return edit
  }

  /** 脚本没能做成时换回原来的值并抛出。`submit` 是按了回车或者搜索 */
  async settle(edit: PageEdit, submit = false): Promise<void> {
    let done = false
    try {
      if (!await this.tell(edit, submit)) await this.tell(edit, submit)
      done = true
    } finally {
      const back = this.edits.end(edit, done)
      if (back !== undefined) this.put(edit.key, back)
    }
    if (edit.held == null) return
    await sleep(REDRAW_WAIT_MS)
    const held = this.edits.refused(edit)
    if (held !== undefined) this.put(edit.key, held)
  }

  /** 脚本已经重新启动过时返回 false，这时页面重新载入过了，再说一次就行 */
  private async tell(edit: PageEdit, submit: boolean): Promise<boolean> {
    const block = this.find(edit.key)
    if (!block || !isValueBlock(block)) return true
    const submitted = submit && (block.type === 'input' || block.type === 'search') ? block.onSubmit : null
    const run = submitted ?? block.onChange
    return run == null || await this.send(run, edit.value)
  }

  private async send(run: number, value?: unknown): Promise<boolean> {
    const answer = await this.host.tap('page.run', this.message(value === undefined ? { run } : { run, value }))
    if (!isGone(answer)) return true
    await this.load()
    return false
  }

  /** 列表快翻到底了，接着取下一页。没取到时停下来等用户重试 */
  more(key: string): Promise<void> {
    return this.turning.run(async () => {
      const from = this.paged(key)?.paging
      if (from && !this.closed) await this.turnPage(key, from)
    })
  }

  private async turnPage(key: string, from: PagePaging): Promise<void> {
    try {
      const answer = await this.call('page.more', { run: from.run, block: key, page: from.next })
      if (isGone(answer)) await this.load()
      else await this.append(key, from, isFields(answer) ? answer : {})
    } catch (error) {
      this.note(toModFailure(error).message)
      await this.revise(key, block => (isPaged(block) && block.paging === from ? { ...block, paging: { ...from, failed: true } } : null))
    }
  }

  private append(key: string, from: PagePaging, answer: Fields): Promise<void> {
    const items = Array.isArray(answer.items) ? answer.items : []
    return this.revise(key, (block, reader) => {
      // 等的时候整页换过内容，这一页已经接不上了
      if (!isPaged(block) || block.paging !== from) return null
      const wanted = answer.hasMore === true && items.length > 0
      const full = block.items.length + items.length >= MAX_LISTED
      if (wanted && full) this.note(`a list stops at ${MAX_LISTED} items`)
      return reader.append(block, items, wanted && !full ? { run: from.run, next: from.next + 1, failed: false } : null)
    })
  }

  find(key: string): PageBlock | null {
    return findBlock(this.state.value.blocks, key)
  }

  private paged(key: string): PagedBlock | null {
    const block = this.find(key)
    return block && isPaged(block) ? block : null
  }

  /** 写了编号的控件现在是什么值，弹窗用它回答 */
  values(): Record<string, PageValue> {
    const named = everyBlock(this.state.value.blocks).filter(isValueBlock).filter(block => !block.key.includes('#'))
    return Object.fromEntries(named.map(block => [block.key, shownOf(block)] as const).filter(([, value]) => value !== null))
  }

  /** 模组更新过或者重新打开了。看得见时马上重新载入，看不见时等用户回来 */
  async renew(): Promise<void> {
    if (this.shown) await this.load()
    else this.expired = true
  }

  /** 页面被别的内容盖住或者应用退到后台时告诉脚本停下定时的更新 */
  async setShown(visible: boolean): Promise<void> {
    if (this.shown === visible || this.closed) return
    this.shown = visible
    if (!visible) this.hiddenAt = Date.now()
    const stale = this.state.value.ready && Date.now() - this.hiddenAt > STALE_AFTER_MS
    if (visible && (this.expired || stale)) await this.load()
    else this.tellShown()
  }

  get isShown(): boolean {
    return this.shown
  }

  close(): void {
    if (this.closed) return
    this.closed = true
    this.shown = false
    this.host.tell('page.close', this.message())
  }

  /** 脚本送来的整页内容。先送出的可能后到，按编号认先后 */
  show(input: Fields): Promise<void> {
    return this.applying.run(async () => {
      const revision = revisionOf(input)
      const reader = revision > this.state.value.revision ? await this.reader() : null
      if (!reader) return
      const blocks = changeEvery(reader.blocks(input.blocks), this.edits.kept)
      const given = new BlockFields(input)
      this.patch({
        title: given.text('title').trim() || this.state.value.title,
        blocks,
        actions: (given.items('actions') ?? []).slice(0, MAX_ACTIONS).map(item => reader.button(item)),
        ready: true, error: null, revision,
      })
      this.frames?.keep(input)
    })
  }

  /** 接连更新时留出间隔，脚本等前一次画完才送下一次，中间的自然就合并了 */
  async update(input: Fields): Promise<void> {
    const revision = revisionOf(input)
    await this.reached(revision)
    await this.applying.run(() => this.pace())
    for (const item of objectsOf(input.blocks)) {
      if (this.state.value.revision !== revision) return
      const key = textOf(item.id)
      if (key != null && isFields(item.change)) await this.updateBlock(key, item.change, revision)
    }
  }

  private async updateBlock(key: string, change: Fields, revision: number): Promise<void> {
    if (!this.find(key)) this.note(`there is no block with the id ${key} to update`)
    await this.revise(key, async block => {
      if (change.value !== undefined) this.edits.forget(key)
      const reader = await this.reader(keysBeside(this.state.value.blocks, block))
      return reader && this.keepInside(reader.change(block, change))
    }, revision)
  }

  /** 换进来的内容里可能有用户正在改的控件 */
  private keepInside(block: PageBlock): PageBlock {
    return isHolder(block) ? withInside(block, inside => changeEvery(inside, this.edits.kept)) : block
  }

  finish(answer: unknown): void {
    this.patch({ finished: true, answer: answer ?? null })
  }

  /** 页面已经回到上一层，用户又从那里打开了它 */
  unfinish(): void {
    this.patch({ finished: false, answer: null })
  }

  private reached(revision: number): Promise<void> {
    if (this.state.value.revision >= revision) return Promise.resolve()
    return new Promise(resolve => {
      const stop = watch(this.state, state => { if (state.revision >= revision) done() }, { flush: 'sync' })
      const timer = setTimeout(() => done(), CONTENT_WAIT_MS)
      const done = () => {
        clearTimeout(timer)
        stop()
        resolve()
      }
    })
  }

  private async pace(): Promise<void> {
    const wait = this.appliedAt + UPDATE_INTERVAL_MS - Date.now()
    if (wait > 0) await sleep(wait)
    this.appliedAt = Date.now()
  }

  private put(key: string, value: PageValue): void {
    this.patch({ blocks: replaceBlock(this.state.value.blocks, key, block => (isValueBlock(block) ? withValue(block, value) : block)) })
  }

  /** 排队的时候整页可能已经换过，`revision` 对不上的就是改给上一页的 */
  private revise(
    key: string, change: (block: PageBlock, reader: BlockReader) => PageBlock | null | Promise<PageBlock | null>, revision?: number,
  ): Promise<void> {
    return this.applying.run(async () => {
      const reader = await this.reader()
      if (revision !== undefined && this.state.value.revision !== revision) return
      const block = this.find(key)
      const changed = block && reader && await change(block, reader)
      if (changed && changed !== block) this.patch({ blocks: replaceBlock(this.state.value.blocks, key, () => changed) })
    })
  }

  private reader(taken: Iterable<string> = []): Promise<BlockReader | null> {
    return this.host.reader(taken, message => this.note(message))
  }

  /** 同一句话只写一次，每秒更新的页面才不会把日志刷满 */
  private note(message: string): void {
    if (this.told.size >= MAX_NOTES || this.told.has(message)) return
    this.told.add(message)
    this.host.log(`page ${this.target.page}: ${message}`)
  }
}
