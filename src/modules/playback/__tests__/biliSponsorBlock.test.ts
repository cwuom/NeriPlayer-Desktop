import { describe, expect, it } from 'vitest'
import {
  BiliSponsorBlockSession,
  BiliSponsorBlockSkipTracker,
  biliSponsorBlockTarget,
  type BiliSponsorBlockSegment,
  type BiliSponsorBlockTarget,
} from '@/modules/playback/biliVideoSkip'

const segment = (uuid: string, startMs: number, endMs: number, category = 'sponsor'): BiliSponsorBlockSegment =>
  ({ uuid, category, startMs, endMs })

// 移植自 Android BiliSponsorBlockSkipPolicyTest
describe('BiliSponsorBlockSkipTracker', () => {
  it('future, completed and out of duration segments never extend a skip', () => {
    const tracker = new BiliSponsorBlockSkipTracker()
    expect(tracker.nextSkipPosition([
      segment('future', 15_000, 20_000),
      segment('past', 0, 5_000),
      segment('invalid', 9_000, 40_000),
    ], 10_000, 30_000)).toBeNull()
    expect(tracker.nextSkipPosition([segment('unknown-duration', 9_000, 40_000)], 10_000, 0)).toBe(40_000)
  })

  it('overlapping segments jump to the furthest end only once', () => {
    const tracker = new BiliSponsorBlockSkipTracker()
    const segments = [segment('short', 10_000, 15_000), segment('long', 12_000, 20_000, 'music_offtopic')]

    expect(tracker.nextSkipPosition(segments, 12_500, 30_000)).toBe(20_000)
    expect(tracker.nextSkipPosition(segments, 13_000, 30_000)).toBeNull()
  })

  it('touching segments are skipped as one continuous range', () => {
    const tracker = new BiliSponsorBlockSkipTracker()
    const segments = [
      segment('first', 10_000, 15_000),
      segment('second', 15_000, 25_000, 'filler'),
      segment('third', 24_000, 30_000, 'padding'),
    ]

    expect(tracker.nextSkipPosition(segments, 12_000, 35_000)).toBe(30_000)
    expect(tracker.nextSkipPosition(segments, 16_000, 35_000)).toBeNull()
  })

  it('a segment listed before the one it continues still joins the same jump', () => {
    const tracker = new BiliSponsorBlockSkipTracker()
    const segments = [
      segment('later', 15_000, 25_000),
      segment('current', 10_000, 16_000),
    ]

    expect(tracker.nextSkipPosition(segments, 12_000, 30_000)).toBe(25_000)
    // 两个片段都记为已跳过：拖回 'later' 中间不会再跳
    expect(tracker.nextSkipPosition(segments, 24_500, 30_000)).toBeNull()
  })

  it('a negative position counts as the start of the video', () => {
    const tracker = new BiliSponsorBlockSkipTracker()

    expect(tracker.nextSkipPosition([segment('intro', 0, 8_000, 'intro')], -500, 30_000)).toBe(8_000)
  })

  it('rewinding rearms a previously skipped segment', () => {
    const tracker = new BiliSponsorBlockSkipTracker()
    const segments = [segment('segment', 10_000, 20_000)]

    expect(tracker.nextSkipPosition(segments, 12_000, 30_000)).toBe(20_000)
    expect(tracker.nextSkipPosition(segments, 15_000, 30_000)).toBeNull()
    expect(tracker.nextSkipPosition(segments, 5_000, 30_000)).toBeNull()
    expect(tracker.nextSkipPosition(segments, 12_000, 30_000)).toBe(20_000)
  })
})

describe('biliSponsorBlockTarget', () => {
  it('prefers the resolved page duration and falls back to the track duration', () => {
    expect(biliSponsorBlockTarget({ bvid: 'BV1', cid: 2, durationMs: 245_000 }, 300_000))
      .toEqual({ bvid: 'BV1', cid: 2, durationMs: 245_000 })
    expect(biliSponsorBlockTarget({ bvid: 'BV1', cid: 2 }, 300_000.4)).toEqual({ bvid: 'BV1', cid: 2, durationMs: 300_000 })
    expect(biliSponsorBlockTarget({ bvid: 'BV1', cid: 2, durationMs: Number.NaN }, -1)).toEqual({ bvid: 'BV1', cid: 2, durationMs: 0 })
  })
})

const TARGET: BiliSponsorBlockTarget = { bvid: 'BV14741127BN', cid: 42, durationMs: 100_000 }

function deferred<T>() {
  let resolve!: (value: T) => void, reject!: (error: unknown) => void
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail })
  return { promise, resolve, reject }
}

function harness(initiallyEnabled = true) {
  const state = { enabled: initiallyEnabled }
  const requests: { target: BiliSponsorBlockTarget; reply: ReturnType<typeof deferred<BiliSponsorBlockSegment[]>> }[] = []
  const errors: unknown[] = []
  const session = new BiliSponsorBlockSession(
    () => state.enabled,
    target => {
      const reply = deferred<BiliSponsorBlockSegment[]>()
      requests.push({ target, reply })
      return reply.promise
    },
    error => errors.push(error),
  )
  return { state, requests, errors, session }
}

const settle = () => new Promise(resolve => setTimeout(resolve, 0))

describe('BiliSponsorBlockSession', () => {
  it('loads the stored page right away and skips with its segments', async () => {
    const { requests, session } = harness()

    session.prepare('bilibili:BV14741127BN', 1, TARGET)
    expect(requests.map(request => request.target)).toEqual([TARGET])
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBeNull()

    requests[0]!.reply.resolve([segment('intro', 0, 8_000, 'intro')])
    await settle()

    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBe(8_000)
    expect(session.nextSkipPosition('bilibili:other', 1_000, 100_000)).toBeNull()
  })

  it('reloads only when the resolved page or duration differs from what was queried', async () => {
    const { requests, session } = harness()
    session.prepare('bilibili:BV14741127BN', 1, TARGET)

    session.resolve('bilibili:BV14741127BN', 1, { ...TARGET })
    expect(requests).toHaveLength(1)

    const resolved = { ...TARGET, durationMs: 98_000 }
    session.resolve('bilibili:BV14741127BN', 1, resolved)
    expect(requests.map(request => request.target)).toEqual([TARGET, resolved])

    requests[0]!.reply.resolve([segment('stale', 0, 5_000)])
    requests[1]!.reply.resolve([segment('fresh', 0, 6_000)])
    await settle()
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 98_000)).toBe(6_000)
  })

  it('a page resolved without a stored target is queried, and a later request drops late results', async () => {
    const { requests, session } = harness()
    session.prepare('bilibili:BV14741127BN', 1, null)
    expect(requests).toHaveLength(0)

    session.resolve('bilibili:BV14741127BN', 1, TARGET)
    session.prepare('bilibili:BV14741127BN', 2, null)
    requests[0]!.reply.resolve([segment('late', 0, 5_000)])
    await settle()

    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBeNull()
  })

  it('stays offline while disabled, loads once enabled and rearms segments after a toggle', async () => {
    const { state, requests, session } = harness(false)
    session.prepare('bilibili:BV14741127BN', 1, TARGET)
    expect(requests).toHaveLength(0)
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBeNull()

    state.enabled = true
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBeNull()
    expect(requests).toHaveLength(1)
    requests[0]!.reply.resolve([segment('intro', 0, 8_000, 'intro')])
    await settle()
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBe(8_000)
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_200, 100_000)).toBeNull()

    state.enabled = false
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_200, 100_000)).toBeNull()
    state.enabled = true
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_200, 100_000)).toBe(8_000)
    expect(requests).toHaveLength(1)
  })

  it('disabling while a query is running discards it and enabling queries again', async () => {
    const { state, requests, session } = harness()
    session.prepare('bilibili:BV14741127BN', 1, TARGET)
    state.enabled = false
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBeNull()
    requests[0]!.reply.resolve([segment('discarded', 0, 5_000)])
    await settle()

    state.enabled = true
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBeNull()
    expect(requests).toHaveLength(2)
    requests[1]!.reply.resolve([segment('reloaded', 0, 7_000)])
    await settle()
    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBe(7_000)
  })

  it('a failed query counts as no segments instead of retrying every tick', async () => {
    const { requests, errors, session } = harness()
    session.prepare('bilibili:BV14741127BN', 1, TARGET)
    requests[0]!.reply.reject(new Error('ipc failed'))
    await settle()

    expect(session.nextSkipPosition('bilibili:BV14741127BN', 1_000, 100_000)).toBeNull()
    session.prepare('bilibili:BV14741127BN', 1, TARGET)
    expect(requests).toHaveLength(1)
    expect(errors).toHaveLength(1)
  })

  it('uses the target duration when the player has not reported one yet', async () => {
    const { requests, session } = harness()
    session.prepare('bilibili:BV14741127BN', 1, TARGET)
    requests[0]!.reply.resolve([segment('outro', 90_000, 100_000, 'outro'), segment('beyond', 95_000, 120_000)])
    await settle()

    expect(session.nextSkipPosition('bilibili:BV14741127BN', 91_000, 0)).toBe(100_000)
  })
})
