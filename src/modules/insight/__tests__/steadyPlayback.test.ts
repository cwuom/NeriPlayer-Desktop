import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, ref } from 'vue'
import { STEADY_PLAYBACK_MS, watchSteadyPlayback, type SteadyPlaybackState } from '../steadyPlayback'

const song = (key: string, playing = true): SteadyPlaybackState<string> => ({ key, track: key, playing })

describe('watchSteadyPlayback', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  async function play(state: { value: SteadyPlaybackState<string> | null }, next: SteadyPlaybackState<string> | null, ms: number) {
    state.value = next
    await nextTick()
    vi.advanceTimersByTime(ms)
  }

  it('fires once per song, only after it has played without a break', async () => {
    const state = ref<SteadyPlaybackState<string> | null>(null)
    const onSteady = vi.fn()
    const stop = watchSteadyPlayback(() => state.value, onSteady)

    await play(state, song('skipped'), STEADY_PLAYBACK_MS - 1)
    await play(state, song('a', false), STEADY_PLAYBACK_MS)
    await play(state, song('a'), STEADY_PLAYBACK_MS - 1)
    await play(state, song('a', false), 10)
    expect(onSteady).not.toHaveBeenCalled()

    await play(state, song('a'), STEADY_PLAYBACK_MS)
    expect(onSteady).toHaveBeenCalledExactlyOnceWith('a')

    // 暂停后继续不再识别，换歌再回来才会
    await play(state, song('a', false), 10)
    await play(state, song('a'), STEADY_PLAYBACK_MS)
    expect(onSteady).toHaveBeenCalledTimes(1)
    await play(state, song('b'), 10)
    await play(state, song('a'), STEADY_PLAYBACK_MS)
    expect(onSteady).toHaveBeenCalledTimes(2)
    stop()
  })

  it('does nothing while disabled or after it is stopped', async () => {
    const state = ref<SteadyPlaybackState<string> | null>(song('a'))
    const onSteady = vi.fn()
    const stop = watchSteadyPlayback(() => state.value, onSteady)
    await play(state, null, STEADY_PLAYBACK_MS)
    await play(state, song('a'), 10)
    stop()
    vi.advanceTimersByTime(STEADY_PLAYBACK_MS)
    expect(onSteady).not.toHaveBeenCalled()
  })
})
