import { describe, expect, it } from 'vitest'
import { updateServerClock, type ServerClock } from '../playbackSync'

/** 1000 发出、1400 收到，服务器在中点 1200 时是 10200 */
const pong = { serverNowMs: 10_200, sentAtElapsedMs: 1_000, nowElapsedMs: 1_400 }
const message = { serverNowMs: 10_200, nowElapsedMs: 1_200 }
const measured: ServerClock = { offsetMs: 9_000, roundTrip: true }

describe('estimating the clock of the room server', () => {
  it('takes the middle of a round trip and the arrival of an ordinary message', () => {
    expect(updateServerClock(null, pong)).toEqual(measured)
    expect(updateServerClock(null, message)).toEqual({ offsetMs: 9_000, roundTrip: false })
  })

  it('smooths samples of the same kind', () => {
    expect(updateServerClock({ offsetMs: 9_200, roundTrip: true }, pong)?.offsetMs).toBe(9_140)
    expect(updateServerClock({ offsetMs: 9_200, roundTrip: false }, message)?.offsetMs).toBe(9_140)
  })

  it('trusts a round trip more than messages that travelled one way', () => {
    expect(updateServerClock({ offsetMs: 5_000, roundTrip: false }, pong)).toEqual(measured)
    expect(updateServerClock(measured, { ...message, serverNowMs: 99_000 })).toBe(measured)
  })

  it('starts over after the clock of this computer has changed', () => {
    const stale: ServerClock = { offsetMs: 5_000, roundTrip: true, stale: true }
    expect(updateServerClock(stale, pong)).toEqual(measured)
    expect(updateServerClock(stale, message)).toEqual({ offsetMs: 9_000, roundTrip: false })
  })

  it.each([
    ['no time', { ...pong, serverNowMs: null }],
    ['a time that is no number', { ...pong, serverNowMs: Number.NaN }],
    ['a zero time', { ...pong, serverNowMs: 0 }],
    ['an answer from before the question', { ...pong, nowElapsedMs: 900 }],
    ['an answer after more than 30 seconds', { ...pong, nowElapsedMs: 31_001 }],
  ])('keeps the estimate when it gets %s', (_, sample) => {
    expect(updateServerClock(measured, sample)).toBe(measured)
    expect(updateServerClock(null, sample)).toBeNull()
  })
})
