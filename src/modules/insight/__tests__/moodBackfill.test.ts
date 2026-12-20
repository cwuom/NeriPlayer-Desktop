import { describe, expect, it, vi } from 'vitest'
import { MOOD_BACKFILL_BATCH, MOOD_BACKFILL_LIMIT, runMoodBackfill } from '../moodBackfill'
import type { MoodBackfillBatch } from '../trackMoodApi'

function setup(batches: Array<Partial<MoodBackfillBatch>>) {
  const ask = vi.fn(async () => ({ asked: 8, updated: 0, remaining: 1_000, failedKeys: [], ...batches.shift() }))
  return { ask, onUpdated: vi.fn(), keys: () => ['a', 'b', 'c', 'd'], isActive: () => true }
}

describe('runMoodBackfill', () => {
  it('continues until nothing remains and reports only batches that found something', async () => {
    const options = setup([{ updated: 3 }, {}, { asked: 2, updated: 1, remaining: 0 }])
    await runMoodBackfill(options)
    expect(options.ask).toHaveBeenCalledTimes(3)
    expect(options.ask).toHaveBeenCalledWith(['a', 'b', 'c', 'd'], MOOD_BACKFILL_BATCH)
    expect(options.onUpdated).toHaveBeenCalledTimes(2)
  })

  it('refreshes once for a partially saved batch and propagates the error', async () => {
    const options = setup([])
    const error = new Error('failed to save the second song')
    options.ask.mockRejectedValueOnce(error)

    await expect(runMoodBackfill(options)).rejects.toBe(error)
    expect(options.onUpdated).toHaveBeenCalledTimes(1)
    expect(options.ask).toHaveBeenCalledTimes(1)
  })

  it('stops at the limit, when the page closes and when there is nothing left to ask', async () => {
    const limited = setup([])
    await runMoodBackfill(limited)
    expect(limited.ask).toHaveBeenCalledTimes(MOOD_BACKFILL_LIMIT / 8)

    const closing = setup([])
    let active = true
    closing.ask.mockImplementation(async () => {
      active = false
      return { asked: 8, updated: 0, remaining: 5, failedKeys: [] }
    })
    await runMoodBackfill({ ...closing, isActive: () => active })
    expect(closing.ask).toHaveBeenCalledTimes(1)

    const done = setup([{ asked: 0 }])
    await runMoodBackfill(done)
    expect(done.ask).toHaveBeenCalledTimes(1)
  })

  it('stops without an empty request when all remaining keys failed in this run', async () => {
    const options = setup([{ asked: 2, failedKeys: ['a', 'b'], remaining: 2 }])
    await runMoodBackfill({ ...options, keys: () => ['a', 'b'] })
    expect(options.ask).toHaveBeenCalledTimes(1)
    expect(options.ask).toHaveBeenCalledWith(['a', 'b'], MOOD_BACKFILL_BATCH)
    expect(options.onUpdated).not.toHaveBeenCalled()
  })

  it('skips songs that failed and gives up after a run of failures', async () => {
    const options = setup([{ failedKeys: ['a'] }, { failedKeys: ['b', 'c', 'd'] }])
    await runMoodBackfill(options)
    expect(options.ask).toHaveBeenLastCalledWith(['b', 'c', 'd'], MOOD_BACKFILL_BATCH)
    expect(options.ask).toHaveBeenCalledTimes(2)

    // 下一轮从头再试，断网时失败的歌不会一直补不上
    await runMoodBackfill({ ...options, keys: () => ['a'] })
    expect(options.ask).toHaveBeenNthCalledWith(3, ['a'], MOOD_BACKFILL_BATCH)
  })
})
