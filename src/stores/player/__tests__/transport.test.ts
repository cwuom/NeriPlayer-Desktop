import { beforeEach, describe, expect, it, vi } from 'vitest'
import { hasPageWork } from '@/modules/persistence/pageWork'
import { deferred } from '@/stores/__tests__/storeTestUtils'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  settings: { fadeIn: true, fadeInDuration: 400.4, fadeOutDuration: 800.6 },
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => mocks.settings }))

import { sendPause, sendResume } from '../transport'

describe('pause and resume commands', () => {
  beforeEach(() => {
    mocks.invoke.mockReset()
    Object.assign(mocks.settings, { fadeIn: true, fadeInDuration: 400.4, fadeOutDuration: 800.6 })
  })

  it('fades with the matching duration and holds the page until the fade is committed', async () => {
    for (const [send, command, durationMs] of [
      [sendPause, 'pause_with_fade', 801], [sendResume, 'resume_with_fade', 400],
    ] as const) {
      const fade = deferred<void>()
      mocks.invoke.mockReturnValueOnce(fade.promise)
      const done = send()
      expect(mocks.invoke).toHaveBeenLastCalledWith(command, { durationMs })
      expect(hasPageWork()).toBe(true)
      fade.resolve()
      await done
      expect(hasPageWork()).toBe(false)
    }
  })

  it('sends the plain command when fading is off or has no length', async () => {
    Object.assign(mocks.settings, { fadeInDuration: 0, fadeOutDuration: 0 })
    await sendPause()
    await sendResume()
    Object.assign(mocks.settings, { fadeIn: false, fadeInDuration: 400, fadeOutDuration: 800 })
    await sendPause()
    await sendResume()
    expect(mocks.invoke.mock.calls).toEqual([['pause'], ['resume'], ['pause'], ['resume']])
  })

  it('releases the page when the command fails', async () => {
    mocks.invoke.mockRejectedValueOnce(new Error('device gone'))
    await expect(sendPause()).rejects.toThrow('device gone')
    expect(hasPageWork()).toBe(false)
  })
})
