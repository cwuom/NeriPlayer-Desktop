import { describe, expect, it } from 'vitest'
import {
  HeartbeatFailureGate, heartbeatSongId, nextShuffleButtonMode, planHeartbeatInsertion, planHeartbeatRemoval,
  planShuffleModeSteps, resolveShuffleButtonMode, upcomingHeartbeatCount,
} from '@/modules/playback/heartbeat'
import type { TrackInfo } from '@/types/track'

function track(id: string): TrackInfo {
  return { id, title: id, artist: 'artist', album: '', durationMs: 1000, coverUrl: '', audioUrl: '' }
}

const ids = (tracks: TrackInfo[]) => tracks.map(item => item.id)

describe('heartbeatSongId', () => {
  it('only accepts positive NetEase numeric ids', () => {
    expect(heartbeatSongId(track('netease:123'))).toBe(123)
    expect(heartbeatSongId(track('netease:0'))).toBeNull()
    expect(heartbeatSongId(track('bilibili:BV1xx'))).toBeNull()
    expect(heartbeatSongId(track('netease:12a'))).toBeNull()
    expect(heartbeatSongId(null)).toBeNull()
  })
})

describe('heartbeat queue plan', () => {
  const queue = ['a', 'b', 'h1', 'h2', 'c'].map(track)

  it('counts only the heartbeat songs directly after the current one', () => {
    const inserted = new Set(['h1', 'h2'])
    expect(upcomingHeartbeatCount(queue, 1, inserted)).toBe(2)
    expect(upcomingHeartbeatCount(queue, 0, inserted)).toBe(0)
  })

  it('appends a new batch after unplayed heartbeat songs and skips songs already queued', () => {
    const plan = planHeartbeatInsertion(queue, 1, new Set(['h1', 'h2']), ['h3', 'c', 'h4', 'h3'].map(track))
    expect(plan).not.toBeNull()
    expect(plan!.insertAt).toBe(4)
    expect(ids(plan!.added)).toEqual(['h3', 'h4'])
    expect(ids(plan!.queue)).toEqual(['a', 'b', 'h1', 'h2', 'h3', 'h4', 'c'])
    // 原数组不被改动，调用方整体替换队列
    expect(ids(queue)).toEqual(['a', 'b', 'h1', 'h2', 'c'])
  })

  it('returns null when nothing new can be inserted or the index is invalid', () => {
    expect(planHeartbeatInsertion(queue, 1, new Set(), [track('c')])).toBeNull()
    expect(planHeartbeatInsertion(queue, -1, new Set(), [track('x')])).toBeNull()
    expect(planHeartbeatInsertion(queue, 9, new Set(), [track('x')])).toBeNull()
  })

  it('restores the original queue on removal, keeping the playing song and its position', () => {
    const played = ['h0', 'a', 'h1', 'b', 'h2'].map(track)
    const result = planHeartbeatRemoval(played, 2, new Set(['h0', 'h1', 'h2']))
    expect(ids(result.queue)).toEqual(['a', 'h1', 'b'])
    expect(result.currentIndex).toBe(1)
    expect(result.removed).toBe(2)
  })
})

describe('shuffle button modes', () => {
  it('cycles off -> shuffle -> heartbeat -> off only when heartbeat is available', () => {
    expect(nextShuffleButtonMode('off', true)).toBe('shuffle')
    expect(nextShuffleButtonMode('shuffle', true)).toBe('heartbeat')
    expect(nextShuffleButtonMode('heartbeat', true)).toBe('off')
    expect(nextShuffleButtonMode('shuffle', false)).toBe('off')
  })

  it('hides an enabled heartbeat mode when it is not available for the current song', () => {
    expect(resolveShuffleButtonMode(false, true, true)).toBe('heartbeat')
    expect(resolveShuffleButtonMode(false, true, false)).toBe('off')
    expect(resolveShuffleButtonMode(true, false, true)).toBe('shuffle')
  })

  it('turns heartbeat off before touching shuffle and turns it on last', () => {
    expect(planShuffleModeSteps('heartbeat', true, false)).toEqual([
      { kind: 'shuffle', enabled: false },
      { kind: 'heartbeat', enabled: true },
    ])
    expect(planShuffleModeSteps('shuffle', false, true)).toEqual([
      { kind: 'heartbeat', enabled: false },
      { kind: 'shuffle', enabled: true },
    ])
    expect(planShuffleModeSteps('off', false, false)).toEqual([])
  })
})

describe('HeartbeatFailureGate', () => {
  it('opens once after consecutive failures and stays open until reset', () => {
    const gate = new HeartbeatFailureGate(3)
    expect(gate.recordFailure()).toBe(false)
    gate.recordSuccess()
    expect(gate.recordFailure()).toBe(false)
    expect(gate.recordFailure()).toBe(false)
    expect(gate.recordFailure()).toBe(true)
    expect(gate.isOpen).toBe(true)
    expect(gate.recordFailure()).toBe(false)
    gate.reset()
    expect(gate.isOpen).toBe(false)
  })
})
