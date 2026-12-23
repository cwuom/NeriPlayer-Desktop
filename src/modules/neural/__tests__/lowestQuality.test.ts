import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { lowestQualityUrls, recordingId } from '../lowestQuality'
import { playbackUrlResolver, setDecodableCodecs, type PlaybackSourceSettings } from '@/modules/playback/playbackSource'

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
    setDecodableCodecs(['opus'])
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

  it('takes the original of a server song only when that is small already', async () => {
    const track = song('subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', { source: 'subsonic' })
    const url = 'https://neri-server.invalid/v1/11111111-1111-4111-8111-111111111111/stream/QWJD'
    const original = (bitrateKbps?: number) => ({
      url, details: { suffix: 'mp3', mimeType: 'audio/mpeg', codecLabel: 'MP3', bitrateKbps, durationMs: 180_000, size: 4_000 },
    })
    invoke.mockResolvedValue(original(128))
    expect(recordingId(track, { source: 'subsonic' })).toBe(track.id)
    expect(await lowestQualityUrls(track, { source: 'subsonic' }, settings)).toEqual([url])

    // 没登记码率的也可能是无损文件
    for (const bitrate of [1411, undefined]) {
      playbackUrlResolver.clear()
      invoke.mockResolvedValue(original(bitrate))
      expect(await lowestQualityUrls(track, { source: 'subsonic' }, settings)).toEqual([])
    }
  })

  it('follows a NetEase song to the Bilibili video that plays instead', async () => {
    invoke.mockResolvedValue({ url: 'https://upos.bilivideo.com/low.m4s', bandwidth: 64_000, codecs: 'mp4a.40.2', quality_key: 'low' })
    const playing = { source: 'bilibili' as const, biliVideo: { bvid: 'BV1xx411c7mD', cid: 42 } }
    expect(await lowestQualityUrls(song('netease:1'), playing, settings)).toEqual(['https://upos.bilivideo.com/low.m4s'])
    expect(invoke).toHaveBeenCalledWith('get_bili_audio_url', expect.objectContaining({ bvid: 'BV1xx411c7mD', cid: 42, quality: 'low' }))
  })

  it('leaves out candidates of a higher quality', async () => {
    const stream = (url: string, bandwidth: number, codecs = 'mp4a.40.2') => ({ url: `https://upos.bilivideo.com/${url}`, bandwidth, codecs })
    invoke.mockResolvedValue({
      ...stream('low', 67_000), quality_key: 'low',
      candidates: [stream('low', 67_000), stream('low-backup', 67_000), stream('high', 192_000), stream('hires', 1_411_000, 'flac')],
    })
    const playing = { source: 'bilibili' as const, biliVideo: { bvid: 'BV1xx411c7mD', cid: 42 } }
    expect(await lowestQualityUrls(song('bilibili:BV1xx411c7mD:42'), playing, settings))
      .toEqual(['https://upos.bilivideo.com/low', 'https://upos.bilivideo.com/low-backup'])

    // 没有标准的低音质时，平台可能把高的放在前面
    invoke.mockResolvedValue({
      ...stream('high', 192_000), quality_key: 'high', candidates: [stream('high', 192_000), stream('lowest', 59_000)],
    })
    expect(await lowestQualityUrls(song('bilibili:BV1xx411c7mE:43'), { source: 'bilibili', biliVideo: { bvid: 'BV1xx411c7mE', cid: 43 } }, settings))
      .toEqual(['https://upos.bilivideo.com/lowest'])
  })

  it('leaves out what cannot be decoded', async () => {
    const stream = (url: string, bitrate: number, mime_type: string) => ({ url: `https://r.googlevideo.com/${url}`, stream_type: 'direct', bitrate, mime_type })
    invoke.mockResolvedValue([
      stream('opus', 48_000, 'audio/webm; codecs="opus"'), stream('aac', 128_000, 'audio/mp4; codecs="mp4a.40.2"'),
    ])
    setDecodableCodecs([])
    expect(await lowestQualityUrls(song('youtube:v'), { source: 'youtube' }, settings)).toEqual(['https://r.googlevideo.com/aac'])
  })

  it('has nothing to offer when there is only a high quality', async () => {
    invoke.mockResolvedValue({ ...netease, bitrate: 320_000, level: 'exhigh' })
    expect(await lowestQualityUrls(song('netease:1'), { source: 'netease' }, settings)).toEqual([])
    invoke.mockResolvedValue({ url: 'https://upos.bilivideo.com/video.mp4', bandwidth: 0, mime_type: 'video/mp4', quality_key: 'low' })
    const playing = { source: 'bilibili' as const, biliVideo: { bvid: 'BV1xx411c7mD', cid: 42 } }
    expect(await lowestQualityUrls(song('bilibili:BV1xx411c7mD:42'), playing, settings)).toEqual([])
    invoke.mockResolvedValue({ ...netease, bitrate: 0 })
    expect(await lowestQualityUrls(song('netease:2'), { source: 'netease' }, settings)).toEqual([netease.url])
  })

  it('tells a song without a low quality from one that could not be looked up', async () => {
    const lookUp = () => lowestQualityUrls(song('netease:1'), { source: 'netease' }, settings)
    invoke.mockResolvedValue({ url: null, bitrate: 0, format: '', unavailable_reason: 'no_permission' })
    expect(await lookUp()).toEqual([])
    invoke.mockResolvedValue({ url: null, bitrate: 0, format: '', unavailable_reason: 'requires_login' })
    expect(await lookUp()).toEqual([])
    invoke.mockRejectedValue(new Error('network error'))
    expect(await lowestQualityUrls(song('netease:1'), { source: 'netease' }, settings, { isWanted: () => false })).toBeNull()
  })

  it('resolves again when the addresses it gave did not work', async () => {
    invoke.mockResolvedValue(netease)
    const lookUp = (refresh: boolean) => lowestQualityUrls(song('netease:1'), { source: 'netease' }, settings, { refresh })
    await lookUp(false)
    await lookUp(false)
    expect(invoke).toHaveBeenCalledTimes(1)
    await lookUp(true)
    expect(invoke).toHaveBeenCalledTimes(2)
  })
})

describe('recording identity', () => {
  it('names the recording that plays, not the song asked for', () => {
    const biliVideo = { bvid: 'BV1xx411c7mD', cid: 42 }
    expect(recordingId(song('netease:1'), { source: 'netease' })).toBe('netease:1')
    expect(recordingId(song('1', { source: 'netease' }), { source: 'netease' })).toBe('netease:1')
    expect(recordingId(song('netease:1'), { source: 'bilibili', biliVideo })).toBe('bilibili:BV1xx411c7mD:42')
    expect(recordingId(song('bilibili:BV1xx411c7mD'), { source: 'bilibili', biliVideo })).toBe('bilibili:BV1xx411c7mD:42')
    // 多个分 P 的视频，不知道放的是哪一个
    expect(recordingId(song('bilibili:BV1xx411c7mD'), { source: 'bilibili' })).toBeNull()
    expect(recordingId(song('netease:1'), { source: 'local' })).toBeNull()
    expect(recordingId(song('netease:1'), {})).toBeNull()
  })
})
