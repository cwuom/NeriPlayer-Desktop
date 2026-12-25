// 打开着的模组页面：单独打开的、标签和卡片里的、首页，还有弹窗中间的内容块，都是这一种
import { computed, effectScope, ref, shallowRef, watch, type ComputedRef, type Ref, type ShallowRef } from 'vue'
import i18n from '@/i18n'
import { callMod, reportToMod, tapMod, tellMod } from '@/modules/mods/api'
import { isDeclined, toModFailure } from '@/modules/mods/failure'
import type { ModOperations } from '@/modules/mods/host'
import { knownFailure, tellText, type ModText } from '@/modules/mods/manage/failureText'
import type { PageEdit } from '@/modules/mods/page/edits'
import { homeFrames } from '@/modules/mods/page/frames'
import { loadGlyphs } from '@/modules/mods/page/glyphs'
import type { PageAction, PageValue } from '@/modules/mods/page/model'
import { closePageView, openPageView, pageViewOf, shownPageOwners } from '@/modules/mods/page/pages'
import { packedPicture } from '@/modules/mods/page/pictures'
import { BlockReader } from '@/modules/mods/page/reader'
import type { ModPageView, PageHost, PageState } from '@/modules/mods/page/view'
import { pageSpecOf } from '@/modules/mods/places/bars'
import { clamp } from '@/modules/mods/read'
import type { InstalledMod, ModPageTarget } from '@/modules/mods/types'
import { modAllows, useModsStore } from '@/stores/mods'
import { givenSong, usableCover } from '@/stores/mods/songs'
import { useToastStore } from '@/stores/toast'
import { openModTarget } from './navigation'

export type ModPageUse = 'page' | 'dialog' | 'home'
export interface ModPageLink { modId: string, target: ModPageTarget, use?: ModPageUse }

const TYPING_PAUSE_MS = 300
/** 改动迟迟做不完时，按钮不能一直没有反应 */
const EDIT_WAIT_MS = 10_000
/** 保存新版本时有一小会儿什么也没登记，不能闪一下“已关闭” */
const GONE_AFTER_MS = 1_000
const [NARROWEST_INSET, WIDEST_INSET, PLAIN_INSET] = [8, 64, 16]

/** 包里的图片，或者模组能连的网站上的图片，别的是空文字 */
export const pictureFor = (mod: InstalledMod, url: string): string => packedPicture(mod, url) || usableCover(mod, url)

const quietly = (work: Promise<unknown>): void => { work.catch(() => {}) }

function hostOf(modId: string): PageHost {
  return {
    call: (method, input, options) => callMod(modId, method, input, options),
    tap: (method, input) => tapMod(modId, method, input),
    tell: (name, input) => quietly(tellMod(modId, name, input)),
    log: message => quietly(reportToMod(modId, 'w', message)),
    async reader(taken, note) {
      const glyph = await loadGlyphs()
      const mod = useModsStore().find(modId)
      return mod && new BlockReader({ glyph, note, picture: url => pictureFor(mod, url), song: value => givenSong(mod, value) }, taken)
    },
  }
}

export const tellModText = (text: ModText): string => tellText((key, args) => i18n.global.t(key, args), text)

/** 点了以后没做成。用户自己没同意的不用再说一遍 */
export function tellPressFailure(modId: string, error: unknown): void {
  const failure = toModFailure(error)
  if (isDeclined(failure)) return
  const name = useModsStore().find(modId)?.manifest.name ?? modId
  useToastStore().error(tellModText(knownFailure(failure) ?? { key: 'mods.menu_failed', args: [name] }))
}

/** 看得见的页面是谁的有了变化，告诉后端 */
const reportShown = (): void => useModsStore().setBusy('pages', shownPageOwners())

const settled = (works: Iterable<Promise<unknown>>): Promise<unknown> => Promise.all([...works].map(work => work.catch(() => undefined)))
const waitUpTo = (work: Promise<unknown>, millis: number): Promise<unknown> =>
  Promise.race([work, new Promise(resolve => { setTimeout(resolve, millis) })])

/** 首页最后的样子属于哪个账号、哪一版 */
function framesFor({ modId, target }: ModPageLink) {
  const find = () => useModsStore().find(modId)
  const account = () => `${find()?.accountAt ?? 0}`
  const page = () => `${modId}/${find()?.sha256 ?? ''}/${target.page}`
  return homeFrames(localStorage, account, page)
}

/**
 * 点过的动作不跟着页面走：用户点了马上离开，脚本也会把它做完，做不成时照样提示。
 * 所以关掉时等还没做完的都做完，再告诉脚本
 */
export class OpenedModPage {
  readonly state: ComputedRef<PageState>
  /** 模组关掉了、收回了权限，或者新版本里没有这一页时是 false */
  readonly available: Ref<boolean>
  readonly modId: string
  readonly target: ModPageTarget
  private readonly view: ShallowRef<ModPageView>
  private readonly scope = effectScope(true)
  private readonly use: ModPageUse
  private readonly mods = useModsStore()
  private readonly typed = new Map<string, { edit: PageEdit, timer: ReturnType<typeof setTimeout> }>()
  /** 已经交给脚本、可能还没做完的改动和点击 */
  private readonly edits = new Set<Promise<unknown>>()
  private readonly presses = new Set<Promise<unknown>>()
  private seen = true
  private signIn: number | null = null
  private goneTimer: ReturnType<typeof setTimeout> | undefined

  constructor(private readonly link: ModPageLink) {
    this.modId = link.modId
    this.target = link.target
    this.use = link.use ?? 'page'
    this.available = ref(true)
    this.view = shallowRef(this.opened())
    this.state = computed(() => this.view.value.state.value)
    if (this.use === 'home') void this.view.value.restore()
    this.scope.run(() => watch(() => this.edition(), edition => this.follow(edition), { immediate: true }))
  }

  get mod(): InstalledMod | null {
    return this.mods.find(this.modId)
  }

  /** 两边留多宽 */
  get inset(): number {
    return clamp(pageSpecOf(this.mod, this.target.page)?.inset ?? PLAIN_INSET, NARROWEST_INSET, WIDEST_INSET)
  }

  private opened(): ModPageView {
    const title = pageSpecOf(this.mod, this.target.page)?.title ?? ''
    return openPageView(this.modId, this.target, title, hostOf(this.modId), this.use === 'home' ? framesFor(this.link) : null)
  }

  /** 换了源码就是另一个版本，换了账号也一样。弹窗正开着时登录，里面的内容还要留着，所以它不看账号 */
  private edition(): string | null {
    const mod = this.mod
    if (!mod || !this.offers(mod)) return null
    return `${mod.sha256}/${this.use === 'dialog' ? 0 : mod.signedInAt}`
  }

  private offers(mod: InstalledMod): boolean {
    return this.use === 'dialog' ? modAllows(mod, 'ui.page') : !!pageSpecOf(mod, this.target.page)
  }

  private follow(edition: string | null): void {
    clearTimeout(this.goneTimer)
    if (edition == null) {
      this.goneTimer = setTimeout(() => { this.available.value = false }, GONE_AFTER_MS)
      return
    }
    this.available.value = true
    const signIn = Number(edition.split('/')[1])
    if (this.signIn != null && this.signIn !== signIn) this.startOver()
    this.signIn = signIn
    void this.view.value.renew()
    reportShown()
  }

  /** 上一个账号的标题、内容和没填完的输入都跟着旧的走，它还没做完的事也不会写到新的上面 */
  private startOver(): void {
    this.takeTyped()
    this.retire(this.view.value)
    this.view.value = this.opened()
    if (!this.seen) void this.view.value.setShown(false)
  }

  setShown(visible: boolean): void {
    if (this.seen === visible) return
    this.seen = visible
    void this.view.value.setShown(visible)
    reportShown()
  }

  load(): Promise<void> {
    return this.view.value.load()
  }

  dismissError(): void {
    this.view.value.dismissError()
  }

  more(key: string): void {
    void this.view.value.more(key)
  }

  values(): Record<string, PageValue> {
    return this.view.value.values()
  }

  unfinish(): void {
    this.view.value.unfinish()
  }

  /** 应用能直接打开的先打开，再去做脚本里的事 */
  act(action: PageAction, value?: unknown): void {
    if (action.open) openModTarget(this.modId, action.open)
    if (action.run != null) this.keep(this.presses, this.press(action.run, value))
  }

  /** 刚输入的内容可能还没告诉脚本，或者脚本还没存好，“保存”这样的按钮要用到它 */
  private async press(run: number, value: unknown): Promise<void> {
    const view = this.view.value
    const telling = settled(this.edits)
    const waiting = this.takeTyped()
    await waitUpTo(telling, EDIT_WAIT_MS)
    for (const edit of waiting) await view.settle(edit)
    await view.press(run, value)
  }

  change(key: string, value: PageValue): void {
    this.settle(this.view.value.edit(key, value), false)
  }

  /** 每敲一个字都马上记下来，停一下才告诉脚本 */
  type(key: string, text: string): void {
    this.dropTyped(key)
    const edit = this.view.value.edit(key, text)
    if (!edit) return
    const timer = setTimeout(() => {
      this.typed.delete(key)
      this.settle(edit, false)
    }, TYPING_PAUSE_MS)
    this.typed.set(key, { edit, timer })
  }

  /** 按了回车或者搜索 */
  submit(key: string, text: string): void {
    this.dropTyped(key)
    this.settle(this.view.value.edit(key, text), true)
  }

  private settle(edit: PageEdit | null, submit: boolean): void {
    if (edit) this.keep(this.edits, this.view.value.settle(edit, submit))
  }

  private dropTyped(key: string): void {
    const typed = this.typed.get(key)
    if (typed) clearTimeout(typed.timer)
    this.typed.delete(key)
  }

  /** 还在等用户停笔的，拿走以后由调用的人告诉脚本 */
  private takeTyped(): PageEdit[] {
    const waiting = [...this.typed].map(([key, { edit }]) => { this.dropTyped(key); return edit })
    return waiting
  }

  private keep(works: Set<Promise<unknown>>, work: Promise<unknown>): void {
    works.add(work)
    work.catch(error => tellPressFailure(this.modId, error)).finally(() => works.delete(work)).catch(() => {})
  }

  /** 脚本手里的页面一关，还没轮到的动作就找不到它了，所以等都做完再关 */
  private retire(view: ModPageView): void {
    const left = [...this.edits, ...this.presses]
    if (!left.length) return closePageView(view)
    void view.setShown(false)
    void settled(left).then(() => closePageView(view))
  }

  close(): void {
    clearTimeout(this.goneTimer)
    this.scope.stop()
    this.takeTyped().forEach(edit => this.settle(edit, false))
    this.retire(this.view.value)
    this.seen = false
    reportShown()
  }
}

const KEPT_PAGES = 12
const kept = new Map<string, OpenedModPage>()

/** 去了别的页面再回来，还是原来那一页：内容、填了一半的字和翻到第几页都在。放得太久的先关掉 */
export function keepModPage(key: string, page: OpenedModPage): void {
  page.setShown(false)
  if (kept.get(key) !== page) kept.get(key)?.close()
  kept.delete(key)
  kept.set(key, page)
  for (const [old, one] of kept) {
    if (kept.size <= KEPT_PAGES) break
    kept.delete(old)
    one.close()
  }
}

export function takeModPage(key: string, link: ModPageLink): OpenedModPage {
  const known = kept.get(key)
  kept.delete(key)
  if (known && known.available.value && !known.state.value.finished) {
    known.setShown(true)
    return known
  }
  known?.close()
  return new OpenedModPage(link)
}

export function closeKeptPages(): void {
  kept.forEach(page => page.close())
  kept.clear()
}

/** 脚本送来的新内容。页面已经关掉的当作做完了，脚本不用管用户什么时候离开 */
export const pageOperations: ModOperations = {
  'page.show': (input, { modId }) => pageViewOf(modId, input)?.show(input),
  'page.update': (input, { modId }) => pageViewOf(modId, input)?.update(input),
  'page.back': (input, { modId }) => pageViewOf(modId, input)?.finish(input.answer),
}
