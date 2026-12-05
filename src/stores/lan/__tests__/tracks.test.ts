import { describe, expect, it } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { fromLanTrack, toLanTrack } from '../tracks'

function track(overrides: Partial<TrackInfo>): TrackInfo {
  return {
    id: '1',
    title: 'Song',
    artist: 'Artist',
    album: 'Album',
    durationMs: 215_000,
    coverUrl: 'https://p1.music.126.net/a.jpg',
    audioUrl: 'https://cdn.example/a.mp3',
    source: 'netease',
    ...overrides,
  } as TrackInfo
}

describe('lan track mapping', () => {
  it('keeps online identity but never ships direct audio urls', async () => {
    const mapped = await toLanTrack(track({ id: 'netease:33894312' }))
    expect(mapped).not.toBeNull()
    expect(mapped?.channelId).toBe('netease')
    expect(mapped?.stableKey).toBe('netease:33894312')
    expect(mapped?.streamUrl).toBeUndefined()
    expect(mapped?.streamUrls ?? []).toEqual([])
    expect(mapped?.coverUrl).toBe('https://p1.music.126.net/a.jpg')
  })

  it('replaces local file identity with a digest and drops the local cover', async () => {
    const mapped = await toLanTrack(track({ id: 'local:/Users/me/Music/a.flac', source: 'local', audioUrl: '/Users/me/Music/a.flac', coverUrl: '/tmp/c.jpg' }))
    expect(mapped?.channelId).toBe('local')
    expect(mapped?.audioId).toMatch(/^[0-9a-f]{64}$/)
    expect(JSON.stringify(mapped)).not.toContain('/Users/me')
    expect(mapped?.coverUrl).toBeUndefined()
  })

  it('rejects sources Android rooms cannot play', async () => {
    expect(await toLanTrack(track({ id: 'qq:003a', source: 'qq' as TrackInfo['source'] }))).toBeNull()
  })

  it('shows private room tracks without pretending they are playable locally', () => {
    const shown = fromLanTrack({ stableKey: 'local:abc', channelId: 'local', audioId: 'abc', name: 'N', artist: 'A', durationMs: 0 })
    expect(shown.source).toBe('lan')
    expect(shown.audioUrl).toBe('')
    expect(shown.title).toBe('N')
  })
})
