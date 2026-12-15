import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { AutoSyncTimers, type AutoSyncTimer } from '../autoSyncTimers'

describe('AutoSyncTimers', () => {
  let fired: AutoSyncTimer[]
  let timers: AutoSyncTimers

  beforeEach(() => {
    vi.useFakeTimers()
    vi.setSystemTime(1_000_000)
    fired = []
    timers = new AutoSyncTimers(timer => fired.push(timer))
  })

  afterEach(() => {
    timers.dispose()
    vi.useRealTimers()
  })

  it('keeps a batch window from its first change and restarts a debounce', () => {
    timers.start()
    timers.schedule('historyBatch', 10_000)
    timers.reschedule('debounce', 5_000)
    vi.advanceTimersByTime(4_000)
    timers.schedule('historyBatch', 10_000)
    timers.reschedule('debounce', 5_000)
    expect(timers.deadlines()).toEqual({ historyBatch: 1_010_000, debounce: 1_009_000 })

    vi.advanceTimersByTime(5_000)
    expect(fired).toEqual(['debounce'])
    vi.advanceTimersByTime(1_000)
    expect(fired).toEqual(['debounce', 'historyBatch'])
    expect(timers.deadlines()).toEqual({})
  })

  it('carries restored deadlines before starting and fires overdue ones at once', () => {
    timers.restore({ historyBatch: 999_000, periodic: 1_060_000 })
    timers.schedule('historyBatch', 10_000)
    vi.advanceTimersByTime(60_000)
    // 同步配置就绪前不计时，释放时原样交出
    expect(fired).toEqual([])
    expect(timers.deadlines()).toEqual({ historyBatch: 999_000, periodic: 1_060_000 })

    timers.start()
    vi.advanceTimersByTime(0)
    expect(fired).toEqual(['historyBatch', 'periodic'])
  })

  it('ignores missing or invalid restored deadlines', () => {
    timers.restore(undefined)
    timers.restore({ debounce: Number.NaN })
    expect(timers.deadlines()).toEqual({})
  })

  it('cancels a pending timer and stops everything on dispose', () => {
    timers.start()
    timers.schedule('historyProgress', 30_000)
    timers.cancel('historyProgress')
    timers.schedule('periodic', 60_000)
    timers.dispose()
    vi.advanceTimersByTime(60_000)
    expect(fired).toEqual([])
    expect(timers.deadlines()).toEqual({})

    // dispose 之后重新 restore 的任务等 start() 才计时
    timers.restore({ debounce: 1_000_000 })
    vi.advanceTimersByTime(1_000)
    expect(fired).toEqual([])
  })
})
