// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, defineComponent, h, nextTick, ref, type App } from 'vue'
import { installBrokenPageRecovery } from '@/integrations/brokenPageRecovery'

const reload = vi.fn()
const log = vi.fn<(message: string) => void>()
let busy = false
let kept: Map<string, string>
let app: App

const storage = {
  getItem: (key: string) => kept.get(key) ?? null,
  setItem: (key: string, value: string) => void kept.set(key, value),
}

function report(info: string) {
  app.config.errorHandler!(new TypeError("null is not an object (evaluating 'node.parentNode')"), null, info)
}

beforeEach(() => {
  vi.useFakeTimers()
  kept = new Map()
  busy = false
  app = createApp({ render: () => null })
  installBrokenPageRecovery(app, { isBusy: () => busy, log, reload, storage })
})

afterEach(() => {
  vi.restoreAllMocks()
  vi.useRealTimers()
  reload.mockReset()
  log.mockReset()
})

describe('installBrokenPageRecovery', () => {
  it.each(['component update', 'https://vuejs.org/error-reference/#runtime-15'])('reloads once updates keep failing: %s', (info) => {
    report(info)
    expect(reload).not.toHaveBeenCalled()
    report(info)
    report(info)
    expect(reload).toHaveBeenCalledOnce()
    expect(log.mock.calls[0][0]).toContain('node.parentNode')
  })

  it('recognises a real update that fails halfway', async () => {
    const step = ref(0)
    app = createApp(defineComponent(() => () => h('div', [step.value % 2 ? h('b') : h('i')])))
    installBrokenPageRecovery(app, { isBusy: () => false, log, reload, storage })
    const root = document.createElement('div')
    app.mount(root)
    vi.spyOn(root.firstElementChild!, 'insertBefore').mockImplementation(() => { throw new TypeError('node is gone') })
    step.value++
    await nextTick()
    expect(log.mock.calls[0][0]).toContain('node is gone')
    step.value++
    await nextTick()
    expect(reload).toHaveBeenCalledOnce()
  })

  it('only records errors that leave the page working', () => {
    for (let i = 0; i < 5; i++) report('native event handler')
    report('component update')
    vi.advanceTimersByTime(31_000)
    report('component update')
    expect(log).toHaveBeenCalledTimes(7)
    expect(reload).not.toHaveBeenCalled()
  })

  it('waits for running work and for the window to be shown', () => {
    busy = true
    const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true)
    report('component update')
    report('component update')
    vi.advanceTimersByTime(2_000)
    busy = false
    vi.advanceTimersByTime(2_000)
    expect(reload).not.toHaveBeenCalled()
    hidden.mockReturnValue(false)
    vi.advanceTimersByTime(500)
    expect(reload).toHaveBeenCalledOnce()
  })

  it('does not keep reloading a page that breaks again at once', () => {
    kept.set('neri:broken-page-reload', String(Date.now() - 5_000))
    report('component update')
    report('component update')
    expect(reload).not.toHaveBeenCalled()
    expect(log.mock.lastCall?.[0]).toContain('broke again')
  })
})
