import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { PlaybackUrlResolver, type PlaybackSourceSettings } from '@/modules/playback/playbackSource'

const invokeMock = vi.hoisted(() =>
  vi.fn<(command: string, args?: Record<string, unknown>) => Promise<unknown>>(),
)

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))

const settings: PlaybackSourceSettings = {
  neteaseQuality: 'exhigh',
  qqMusicQuality: 'high',
  biliQuality: 'high',
  youtubeQuality: 'high',
}

const biliTrack = (overrides: Partial<TrackInfo>): TrackInfo => ({
  id: 'bilibili:BV1xx411c7mD', title: 'Custom name', artist: 'artist', album: 'Bilibili',
  durationMs: 180_000, coverUrl: '', audioUrl: '', source: 'bilibili', ...overrides,
})

describe('Bilibili playback requests', () => {
  beforeEach(() => {
    invokeMock.mockReset()
    invokeMock.mockImplementation(async () => ({
      url: `https://audio.example/bili-${invokeMock.mock.calls.length}`,
      bandwidth: 192_000, codecs: 'mp4a.40.2', candidates: [],
    }))
  })

  async function requestOf(track: TrackInfo) {
    const resolved = await new PlaybackUrlResolver().resolve(track, settings)
    expect(resolved.type).toBe('success')
    const [command, args] = invokeMock.mock.calls.at(-1)!
    expect(command).toBe('get_bili_audio_url')
    const { bvid, avid, cid, hints } = args!
    return { bvid, avid, cid, hints }
  }

  it('an avid track sends the BV stored in its album so the backend can prefetch the playurl', async () => {
    expect(await requestOf(biliTrack({
      id: 'bilibili:123456:789', album: 'Bilibili|789| BV1xx411c7mD ',
      syncPayload: { audioId: '123456', subAudioId: '789', name: 'song' },
    }))).toEqual({ bvid: 'BV1xx411c7mD', avid: 123456, cid: 789, hints: { title: 'song', legacyId: false } })
  })

  it('an avid track without a well-formed stored BV sends an empty bvid', async () => {
    for (const album of ['Bilibili', 'Bilibili|789|BV123', 'Bilibili|789|BV1xx411c7mD|extra']) {
      expect((await requestOf(biliTrack({ id: 'bilibili:1230002', album }))).bvid).toBe('')
    }
  })

  it('a BV track sends its own id and leaves the avid empty', async () => {
    expect(await requestOf(biliTrack({ id: 'bilibili:BV1uVRiBXETe', album: 'Bilibili|22|BV1xx411c7mD' })))
      .toEqual({ bvid: 'BV1uVRiBXETe', avid: null, cid: 22, hints: { title: 'Custom name', legacyId: true } })
  })
})
