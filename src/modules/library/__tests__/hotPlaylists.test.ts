import { describe, expect, it } from 'vitest'
import type { TrackStat } from '@/stores/playbackStats'
import { buildHotPlaylist } from '../hotPlaylists'

const MINUTE = 60_000

function stat(identityKey: string, playCount: number, totalListenMs: number, lastPlayedAt = 0): TrackStat {
  return {
    identityKey, id: identityKey, name: identityKey, artist: '', album: '', albumId: '',
    coverUrl: null, mediaUri: null, durationMs: 0, totalListenMs, playCount, lastPlayedAt, firstPlayedAt: 0,
  }
}

describe('buildHotPlaylist', () => {
  it('keeps weekly tracks with plays and 10+ minutes, ranked by plays then listen time', () => {
    const items = [
      stat('short', 9, 9 * MINUTE),
      stat('no-plays', 0, 60 * MINUTE),
      stat('b', 3, 20 * MINUTE),
      stat('a', 5, 12 * MINUTE),
      stat('c', 3, 25 * MINUTE),
    ]
    const hot = buildHotPlaylist({ items }, 'week')
    expect(hot.tracks.map(t => t.identityKey)).toEqual(['a', 'c', 'b'])
    expect(hot.totalPlayCount).toBe(11)
  })

  it('requires 30 minutes for the monthly list and breaks ties by recency then key', () => {
    const items = [
      stat('weekly-only', 8, 15 * MINUTE),
      stat('y', 2, 40 * MINUTE, 100),
      stat('x', 2, 40 * MINUTE, 100),
      stat('z', 2, 40 * MINUTE, 200),
    ]
    expect(buildHotPlaylist({ items }, 'month').tracks.map(t => t.identityKey)).toEqual(['z', 'x', 'y'])
  })

  it('does not mutate the source summary order', () => {
    const items = [stat('low', 1, 11 * MINUTE), stat('high', 4, 11 * MINUTE)]
    buildHotPlaylist({ items }, 'week')
    expect(items.map(t => t.identityKey)).toEqual(['low', 'high'])
  })
})
