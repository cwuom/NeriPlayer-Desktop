import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { lowestQualityUrls } from '../lowestQuality'
import { playbackUrlResolver, type PlaybackSourceSettings } from '@/modules/playback/playbackSource'

const invoke = vi.hoisted(() => vi.fn<(command: string, args?: Record<string, unknown>) => Promise<unknown>>())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

const settings: PlaybackSourceSettings = {
  neteaseQuality: 'hires', qqMusicQuality: 'lossless', biliQuality: 'dolby', youtubeQuality: 'very_high',
  neteaseAutoSourceSwitch: true, neteaseLocalSourceFallback: true,
}
const song = (id: string, values: Partial<TrackInfo> = {}): TrackInfo => ({
  id, title: 'song', artist: 'artist', album: 'album', durationMs: 180_000, coverUrl: '', audioUrl: '', ...values,
})
const netease = { url: 'https://m7.music.126.net/low.mp3', bitrate: 128_000, format: 'mp3', level: 'standard' }

describe('lowest quality addresses', () => {
  beforeEach(() => {
    playbackUrlResolver.clear()
    invoke.mockReset()
  })

  it('asks the playing platform for its lowest quality, whatever is playing', async () => {
    invoke.mockResolvedValue(netease)
    expect(await lowestQualityUrls(song('netease:1'), { source: 'netease' }, settings)).toEqual([netease.url])
    expect(invoke).toHaveBeenCalledWith('get_netease_song_url', expect.objectContaining({ songId: 1, quality: 'standard' }))

    invoke.mockResolvedValue([
      { url: 'https://r.googlevideo.com/live.m3u8', stream_type: 'hls', bitrate: 48_000, mime_type: 'audio/mp4' },
      { url: 'https://r.googlevideo.com/low', stream_type: 'direct', bitrate: 48_000, mime_type: 'audio/webm; codecs="opus"' },
    ])
    expect(await lowestQualityUrls(song('youtube:v'), { source: 'youtube' }, settings)).toEqual(['https://r.googlevideo.com/low'])
  })

  it('never takes a clip, a shared stream or a replacement of the song', async () => {
    invoke.mockResolvedValue({ ...netease, is_preview: true })
    expect(await lowestQualityUrls(song('netease:1'), { source: 'netease' }, settings)).toEqual([])
    expect(invoke.mock.calls.every(([command]) => command === 'get_netease_song_url')).toBe(true)

    invoke.mockClear()
    const shared = song('netease:2', { audioUrl: 'https://m7.music.126.net/shared.flac' })
    expect(await lowestQualityUrls(shared, { source: 'netease' }, settings)).toEqual([])
    expect(await lowestQualityUrls(song('netease:3'), { source: 'local' }, settings)).toEqual([])
    expect(await lowestQualityUrls(song('netease:3'), {}, settings)).toEqual([])
    expect(await lowestQualityUrls(song('netease:3'), { source: 'bilibili' }, settings)).toEqual([])
    expect(await lowestQualityUrls(song('local-file'), { source: 'local' }, settings)).toEqual([])
    expect(invoke).not.toHaveBeenCalled()
  })

  it('follows a NetEase song to the Bilibili video that plays instead', async () => {
    invoke.mockResolvedValue({ url: 'https://upos.bilivideo.com/low.m4s', bandwidth: 64_000, codecs: 'mp4a.40.2', quality_key: 'low' })
    const playing = { source: 'bilibili' as const, biliVideo: { bvid: 'BV1xx411c7mD', cid: 42 } }
    expect(await lowestQualityUrls(song('netease:1'), playing, settings)).toEqual(['https://upos.bilivideo.com/low.m4s'])
    expect(invoke).toHaveBeenCalledWith('get_bili_audio_url', expect.objectContaining({ bvid: 'BV1xx411c7mD', cid: 42, quality: 'low' }))
  })
})
