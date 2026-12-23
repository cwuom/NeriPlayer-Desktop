import { describe, expect, it } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { fromLanTrack, fromWireModes, inPlaybackOrder, isLocalFile, isPrivateChannel, toLanQueue, toLanTrack } from '../tracks'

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

  it('shares a server song without revealing the server or its account', async () => {
    const mapped = await toLanTrack(track({
      id: 'subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', source: 'subsonic', coverUrl: 'https://nas.test/rest/getCoverArt.view?id=1#neri-cover=v1:x',
      syncPayload: { channelId: 'subsonic', mediaUri: 'neri-server://11111111-1111-4111-8111-111111111111/song/QWJD' },
    }))
    expect(mapped?.channelId).toBe('subsonic')
    expect(mapped?.audioId).toMatch(/^[0-9a-f]{64}$/)
    expect(JSON.stringify(mapped)).not.toMatch(/nas\.test|11111111|QWJD|neri-server/)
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

  it('clips long text and reuses a known host entry for display', async () => {
    const mapped = await toLanTrack(track({ id: 'netease:1', title: 'x'.repeat(600), album: '', durationMs: -5 }))
    expect(mapped?.name).toHaveLength(512)
    expect(mapped?.album).toBeUndefined()
    expect(mapped?.durationMs).toBe(0)
    const known = track({ id: 'netease:1' })
    expect(fromLanTrack(mapped!, known)).toBe(known)
    expect(fromLanTrack(mapped!).source).toBe('netease')
  })

  it('maps a queue, skips unsupported tracks and keeps the current position', async () => {
    const items = [
      track({ id: 'qq:1', source: 'qq' as TrackInfo['source'] }),
      track({ id: 'netease:2' }),
      track({ id: 'netease:3' }),
    ]
    const mapped = await toLanQueue(items, 2, () => true)
    expect(mapped.tracks.map(item => item.stableKey)).toEqual(['netease:2', 'netease:3'])
    expect(mapped.currentIndex).toBe(1)
    expect(mapped.sources.get('netease:3')).toBe(items[2])
    const dropped = await toLanQueue(items, 0, item => item.audioId !== '2')
    expect(dropped.currentIndex).toBe(-1)
    expect(dropped.tracks).toHaveLength(1)
  })

  it('classifies private sources and reads room play modes', () => {
    expect(isPrivateChannel('subsonic')).toBe(true)
    expect(isPrivateChannel('netease')).toBe(false)
    expect(isLocalFile(track({ id: 'local:/a.mp3', source: 'local', audioUrl: '/a.mp3' }))).toBe(true)
    expect(isLocalFile(track({ id: 'local:/a.mp3', source: 'local', audioUrl: '' }))).toBe(false)
    expect(isLocalFile(track({ id: 'netease:1' }))).toBe(false)
    expect(fromWireModes(null)).toEqual({ repeat: 'off', shuffle: false })
    expect(fromWireModes({ repeatMode: 2, shuffleEnabled: true })).toEqual({ repeat: 'all', shuffle: true })
    expect(fromWireModes({ repeatMode: 9 })).toEqual({ repeat: 'off', shuffle: false })
  })
})

describe('playback order for a new room', () => {
  const queue = ['a', 'b', 'c', 'd'].map(id => track({ id }))

  it('uploads the shuffled play order with the current entry at its position in it', () => {
    const { tracks, index } = inPlaybackOrder(queue, 3, [1, 3, 0, 2], 1)
    expect(tracks.map(item => item.id)).toEqual(['b', 'd', 'a', 'c'])
    expect(index).toBe(1)
  })

  it('keeps the queue as it is when the order does not cover it', () => {
    const { tracks, index } = inPlaybackOrder(queue, 2, [0, 1], 0)
    expect(tracks.map(item => item.id)).toEqual(['a', 'b', 'c', 'd'])
    expect(index).toBe(2)
  })
})
