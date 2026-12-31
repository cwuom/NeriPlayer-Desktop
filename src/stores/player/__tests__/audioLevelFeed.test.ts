// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, ref } from 'vue'

const invoke = vi.hoisted(() => vi.fn(async (..._args: unknown[]) => undefined))
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))

import { useAudioLevelFeed } from '../playbackIndicators'

const sent = () => invoke.mock.calls.map(([, args]) => (args as { wanted: boolean }).wanted)

function setHidden(hidden: boolean) {
  Object.defineProperty(document, 'hidden', { configurable: true, value: hidden })
  document.dispatchEvent(new Event('visibilitychange'))
}

describe('useAudioLevelFeed', () => {
  beforeEach(() => { invoke.mockClear() })
  afterEach(() => { setHidden(false) })

  it('asks for levels only while something visible uses them', async () => {
    const needed = ref(false)
    const app = createApp({
      setup() { useAudioLevelFeed(() => needed.value); return () => null },
    })
    app.mount(document.createElement('div'))
    expect(sent()).toEqual([])

    needed.value = true
    await nextTick()
    setHidden(true)
    setHidden(false)
    needed.value = false
    await nextTick()
    needed.value = true
    await nextTick()
    app.unmount()
    setHidden(true)
    expect(sent()).toEqual([true, false, true, false, true, false])
  })
})
