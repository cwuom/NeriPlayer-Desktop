import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, ref } from 'vue'
import { pollPlayback } from '../playbackPoll'

describe('pollPlayback', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('keeps its pace while playing and slows down while paused', async () => {
    const playing = ref(true)
    const run = vi.fn()
    const stop = pollPlayback({ isPlaying: () => playing.value, changes: () => null, intervalMs: 150, run })
    vi.advanceTimersByTime(1_500)
    expect(run).toHaveBeenCalledTimes(10)

    playing.value = false
    await nextTick()
    expect(run).toHaveBeenCalledTimes(11)
    run.mockClear()
    vi.advanceTimersByTime(10_000)
    expect(run).toHaveBeenCalledTimes(10)

    playing.value = true
    await nextTick()
    run.mockClear()
    vi.advanceTimersByTime(150)
    expect(run).toHaveBeenCalledTimes(1)
    stop()
  })

  it('reacts to a change at once while paused and ends when stopped', async () => {
    const position = ref(1_000)
    const run = vi.fn()
    const stop = pollPlayback({ isPlaying: () => false, changes: () => position.value, intervalMs: 150, run })
    position.value = 2_000
    await nextTick()
    expect(run).toHaveBeenCalledTimes(1)

    stop()
    position.value = 3_000
    await nextTick()
    vi.advanceTimersByTime(5_000)
    expect(run).toHaveBeenCalledTimes(1)
  })
})
