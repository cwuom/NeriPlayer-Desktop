import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ModFailure } from '../../failure'
import type { Fields } from '../../read'
import { homeFrames, HOME_FRAME_KEY } from '../frames'
import { closePageView, openPageView, pageViewOf, shownPageOwners } from '../pages'
import { pageTarget } from '../reader'
import type { ModPageView, PageHost } from '../view'
import { readerOf } from './readers'

type Answer = (input: Fields) => unknown

function pageOf(answers: Record<string, Answer>, frames: Parameters<typeof openPageView>[4] = null) {
  const log: string[] = []
  const told: [string, unknown][] = []
  const calls: string[] = []
  const answer = async (method: string, input: Fields) => {
    calls.push(method)
    return await answers[method]?.(input) ?? null
  }
  const host: PageHost = {
    call: answer, tap: answer,
    tell: (name, input) => { told.push([name, input.shown]) },
    reader: (taken, note) => Promise.resolve(readerOf(taken, { note }).reader),
    log: message => { log.push(message) },
  }
  const view = openPageView('com.example.a', pageTarget('main'), 'Spec title', host, frames)
  return { view, log, told, calls }
}

const content = (revision: number, blocks: unknown[], more: Fields = {}): Fields => ({ revision, blocks, ...more })
const keys = (view: ModPageView) => view.state.value.blocks.map(block => block.key)
const text = (view: ModPageView, key: string) => {
  const block = view.find(key)
  return block?.type === 'text' ? block.text : null
}

beforeEach(() => vi.useFakeTimers())
afterEach(() => vi.useRealTimers())

describe('loading', () => {
  it('shows what the script gives', async () => {
    const { view } = pageOf({ 'page.load': () => content(1, [{ type: 'text', id: 'a' }], { title: 'Mine', actions: [{ title: 'Go', onClick: { '@': 1 } }] }) })
    expect(view.state.value).toMatchObject({ title: 'Spec title', ready: false })
    await view.load()
    expect(view.state.value).toMatchObject({ title: 'Mine', ready: true, loading: false, error: null, revision: 1, actions: [{ title: 'Go' }] })
    expect(keys(view)).toEqual(['a'])
  })

  it('keeps the old content when it fails', async () => {
    let fails = false
    const { view } = pageOf({
      'page.load': () => {
        if (fails) throw new ModFailure('offline')
        return content(1, [{ type: 'text', id: 'a' }])
      },
    })
    await view.load()
    fails = true
    await view.load()
    expect(view.state.value).toMatchObject({ ready: true, loading: false, error: { message: 'offline' } })
    expect(keys(view)).toEqual(['a'])
    view.dismissError()
    expect(view.state.value.error).toBeNull()
  })

  it('ignores content that is older than what is shown', async () => {
    const { view } = pageOf({})
    await view.show(content(3, [{ type: 'text', id: 'new' }]))
    await view.show(content(2, [{ type: 'text', id: 'old' }]))
    expect(keys(view)).toEqual(['new'])
  })

  it('tells the script when it is out of sight and loads again after a long time', async () => {
    const { view, told, calls } = pageOf({ 'page.load': () => content(1, []) })
    await view.load()
    await view.setShown(false)
    await view.setShown(false)
    await view.setShown(true)
    expect(told).toEqual([['page.shown', false], ['page.shown', true]])
    await view.setShown(false)
    vi.advanceTimersByTime(120_000)
    await view.setShown(true)
    expect(calls).toEqual(['page.load', 'page.load'])
    await view.setShown(false)
    await view.renew()
    expect(calls).toHaveLength(2)
    await view.setShown(true)
    expect(calls).toHaveLength(3)
  })
})

describe('updating', () => {
  it('changes a block of the page that is shown', async () => {
    const { view, log } = pageOf({})
    await view.show(content(1, [{ type: 'text', id: 'a', text: 'one' }]))
    const done = view.update({ revision: 1, blocks: [{ id: 'a', change: { text: 'two' } }, { id: 'gone', change: { text: 'x' } }] })
    await vi.runAllTimersAsync()
    await done
    expect(text(view, 'a')).toBe('two')
    expect(log).toEqual(['page main: there is no block with the id gone to update'])
  })

  it('waits for the content it belongs to', async () => {
    const { view } = pageOf({})
    const update = view.update({ revision: 1, blocks: [{ id: 'a', change: { text: 'two' } }] })
    await view.show(content(1, [{ type: 'text', id: 'a', text: 'one' }]))
    await vi.runAllTimersAsync()
    await update
    expect(text(view, 'a')).toBe('two')
  })

  it('drops an update of an earlier page', async () => {
    const { view } = pageOf({})
    await view.show(content(2, [{ type: 'text', id: 'a', text: 'one' }]))
    const update = view.update({ revision: 1, blocks: [{ id: 'a', change: { text: 'late' } }] })
    await vi.runAllTimersAsync()
    await update
    expect(text(view, 'a')).toBe('one')
  })
})

describe('pressing', () => {
  it('does not run twice at once', async () => {
    let finish = () => {}
    const { view, calls } = pageOf({ 'page.run': () => new Promise<null>(resolve => { finish = () => resolve(null) }) })
    const first = view.press(4)
    await view.press(4)
    expect([...view.state.value.running]).toEqual([4])
    finish()
    await first
    expect([calls, view.state.value.running.size]).toEqual([['page.run'], 0])
  })

  it('loads again when the script no longer knows the page', async () => {
    const { view, calls } = pageOf({ 'page.run': () => ({ gone: true }), 'page.load': () => content(1, [{ type: 'text', id: 'a' }]) })
    await view.press(4)
    expect(calls).toEqual(['page.run', 'page.load'])
  })
})

describe('editing', () => {
  const control = { type: 'tabs', id: 't', options: ['a', 'b'], value: 'a', onChange: { '@': 9 } }
  const value = (view: ModPageView) => view.values().t

  it('shows the new value at once and tells the script', async () => {
    const sent: unknown[] = []
    const { view } = pageOf({ 'page.run': (input) => { sent.push([input.run, input.value]) } })
    await view.show(content(1, [control]))
    const edit = view.edit('t', 'b')!
    expect(value(view)).toBe('b')
    await view.settle(edit)
    expect([sent, value(view)]).toEqual([[[9, 'b']], 'b'])
    expect(view.edit('none', 'x')).toBeNull()
  })

  it('goes back when the script fails', async () => {
    const { view } = pageOf({ 'page.run': () => { throw new ModFailure('no') } })
    await view.show(content(1, [control]))
    await expect(view.settle(view.edit('t', 'b')!)).rejects.toThrow('no')
    expect(value(view)).toBe('a')
  })

  it('goes back when the script drew the old value again', async () => {
    let view: ModPageView | null = null
    const page = pageOf({ 'page.run': () => view!.show(content(2, [control])) })
    view = page.view
    await view.show(content(1, [control]))
    const done = view.settle(view.edit('t', 'b')!)
    await vi.advanceTimersByTimeAsync(100)
    expect(value(view)).toBe('b')
    await vi.runAllTimersAsync()
    await done
    expect(value(view)).toBe('a')
  })

  it('says it again after the script restarted', async () => {
    let runs = 0
    let view: ModPageView | null = null
    const redraw = async () => { await view!.show(content(3, [{ ...control, value: 'b' }])) }
    const page = pageOf({ 'page.run': () => (runs++ ? redraw() : { gone: true }), 'page.load': () => content(2, [control]) })
    view = page.view
    const { calls } = page
    await view.show(content(1, [control]))
    await view.settle(view.edit('t', 'b')!)
    expect([calls, value(view)]).toEqual([['page.run', 'page.load', 'page.run'], 'b'])
  })

  it('submits with its own handler', async () => {
    const runs: unknown[] = []
    const { view } = pageOf({ 'page.run': (input) => { runs.push(input.run) } })
    await view.show(content(1, [{ type: 'search', id: 's', onChange: { '@': 1 }, onSubmit: { '@': 2 } }]))
    await view.settle(view.edit('s', 'x')!)
    await view.settle(view.edit('s', 'x')!, true)
    expect(runs).toEqual([1, 2])
  })
})

describe('turning pages', () => {
  const list = { type: 'list', id: 'l', items: ['a'], more: { '@': 5 } }
  const titles = (view: ModPageView) => {
    const block = view.find('l')
    return block?.type === 'list' ? block.items.map(row => row.title) : []
  }

  it('asks for one page after the other', async () => {
    const asked: unknown[] = []
    const { view } = pageOf({
      'page.more': (input) => {
        asked.push(input.page)
        return { items: [`p${input.page}`], hasMore: input.page === 2 }
      },
    })
    await view.show(content(1, [list]))
    await Promise.all([view.more('l'), view.more('l'), view.more('l')])
    expect([asked, titles(view)]).toEqual([[2, 3], ['a', 'p2', 'p3']])
  })

  it('waits for a retry after a failure', async () => {
    let fails = true
    const { view, log } = pageOf({
      'page.more': () => {
        if (fails) throw new ModFailure('offline')
        return { items: ['b'] }
      },
    })
    await view.show(content(1, [list]))
    await view.more('l')
    expect(view.find('l')).toMatchObject({ paging: { failed: true, next: 2 } })
    expect(log).toEqual(['page main: offline'])
    fails = false
    await view.more('l')
    expect([titles(view), view.find('l')]).toMatchObject([['a', 'b'], { paging: null }])
  })

  it('forgets a page that arrives after new content', async () => {
    let view: ModPageView | null = null
    const page = pageOf({
      'page.more': async () => {
        await view!.show(content(2, [{ ...list, items: ['fresh'] }]))
        return { items: ['late'] }
      },
    })
    view = page.view
    await view.show(content(1, [list]))
    await view.more('l')
    expect(titles(view)).toEqual(['fresh'])
  })
})

describe('open pages', () => {
  it('are found by their number and only by their own mod', () => {
    const { view, told } = pageOf({})
    expect(pageViewOf('com.example.a', { view: view.number })).toBe(view)
    expect(() => pageViewOf('com.example.b', { view: view.number })).toThrow('another mod')
    expect(shownPageOwners()).toContain('com.example.a')
    closePageView(view)
    closePageView(view)
    expect(pageViewOf('com.example.a', { view: view.number })).toBeNull()
    expect(told.map(([name]) => name)).toEqual(['page.close'])
  })

  it('finish with an answer', () => {
    const { view } = pageOf({})
    view.finish(undefined)
    expect(view.state.value).toMatchObject({ finished: true, answer: null })
    view.unfinish()
    expect(view.state.value.finished).toBe(false)
  })
})

describe('the last picture of Home', () => {
  function store() {
    const values = new Map<string, string>()
    return {
      values, getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value) },
      removeItem: (key: string) => { values.delete(key) },
    }
  }

  it('is drawn before the script answers', async () => {
    const saved = store()
    const frames = () => homeFrames(saved, () => 'me', () => 'mod/1/main')
    const first = pageOf({ 'page.load': () => content(1, [{ type: 'button', title: 'Go', onClick: { '@': 3 } }], { title: 'Home' }) }, frames())
    await first.view.load()
    await vi.runAllTimersAsync()
    const second = pageOf({}, frames())
    await second.view.restore()
    expect(second.view.state.value).toMatchObject({ title: 'Home', ready: true, blocks: [{ items: [{ action: { run: -1 } }] }] })
  })

  it('is left out when the script was faster, or nothing of it can be drawn', async () => {
    const frames = (blocks: unknown[]) => ({ begin: () => {}, keep: () => {}, read: () => content(1, blocks) })
    const quick = pageOf({ 'page.load': () => content(1, [{ type: 'text', id: 'new' }]) }, frames([{ type: 'text', id: 'old' }]))
    await quick.view.load()
    await quick.view.restore()
    expect(keys(quick.view)).toEqual(['new'])
    const empty = pageOf({}, frames([]))
    await empty.view.restore()
    expect(empty.view.state.value.ready).toBe(false)
    // 没有存标题时用声明里写的
    const plain = pageOf({}, frames([{ type: 'text', id: 'old' }]))
    await plain.view.restore()
    expect(plain.view.state.value).toMatchObject({ title: 'Spec title', ready: true })
  })

  it('belongs to one account and one version', async () => {
    const saved = store()
    let account = 'me'
    const frames = homeFrames(saved, () => account, () => 'v1')
    frames.keep(content(1, [{ type: 'text' }]))
    frames.begin()
    frames.keep(content(1, [{ type: 'text' }]))
    account = 'other'
    await vi.runAllTimersAsync()
    expect(saved.values.size).toBe(0)
    account = 'me'
    frames.keep(content(1, [{ type: 'text' }]))
    await vi.runAllTimersAsync()
    expect(homeFrames(saved, () => 'me', () => 'v1').read()).toMatchObject({ title: null })
    expect(homeFrames(saved, () => 'me', () => 'v2').read()).toBeNull()
    saved.values.set(HOME_FRAME_KEY, 'not json')
    expect(homeFrames(saved, () => 'me', () => 'v1').read()).toBeNull()
  })

  it('is not kept when it is huge', async () => {
    const saved = store()
    const frames = homeFrames(saved, () => 'me', () => 'v1')
    frames.begin()
    frames.keep(content(1, [{ type: 'text', text: 'x'.repeat(300_000) }]))
    await vi.runAllTimersAsync()
    expect(saved.values.size).toBe(0)
  })
})
