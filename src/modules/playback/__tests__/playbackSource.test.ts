import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import {
  PlaybackUrlResolver,
  reportRejectedPlaybackStream,
  resolveDownloadSource,
  setDecodableCodecs,
  type PlaybackSourceSettings,
} from '@/modules/playback/playbackSource'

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

function track(id: string, source = 'youtube'): TrackInfo {
  return {
    id,
    title: id,
    artist: 'artist',
    album: 'album',
    durationMs: 180_000,
    coverUrl: '',
    audioUrl: '',
    source,
  }
}

const rejectedUrl = (videoId: string) => `https://rr1---sn.googlevideo.com/videoplayback?id=${videoId}&pot=fixture`

/** 走一次真实的 YouTube 解析，返回交给后端的 rejectedStreamUrl */
async function rejectedStreamSentFor(videoId: string): Promise<unknown> {
  invokeMock.mockClear()
  await new PlaybackUrlResolver(async () => {}).resolve(track(`youtube:${videoId}`), settings)
  const call = invokeMock.mock.calls.find(([command]) => command === 'get_youtube_audio_url')
  return call?.[1]?.rejectedStreamUrl
}

describe('reportRejectedPlaybackStream', () => {
  beforeEach(() => {
    invokeMock.mockResolvedValue([{
      url: 'https://rr2---sn.googlevideo.com/videoplayback?itag=140',
      bitrate: 128_000,
      mime_type: 'audio/mp4; codecs="mp4a.40.2"',
    }])
  })

  it('hands a rejected googlevideo stream to the next resolution of that video exactly once', async () => {
    reportRejectedPlaybackStream(track('youtube:once'), rejectedUrl('once'))

    expect(await rejectedStreamSentFor('once')).toBe(rejectedUrl('once'))
    expect(await rejectedStreamSentFor('once')).toBeUndefined()
  })

  it('keeps only the latest rejected stream of a video', async () => {
    reportRejectedPlaybackStream(track('youtube:latest'), rejectedUrl('first'))
    reportRejectedPlaybackStream(track('youtube:latest'), rejectedUrl('second'))

    expect(await rejectedStreamSentFor('latest')).toBe(rejectedUrl('second'))
  })

  it('ignores streams of other sources', async () => {
    reportRejectedPlaybackStream(track('other-source', 'netease'), rejectedUrl('other-source'))

    expect(await rejectedStreamSentFor('other-source')).toBeUndefined()
  })

  it.each([
    ['a missing URL', null],
    ['an empty URL', ''],
    ['an unparsable URL', 'not a url'],
    ['a plain http URL', 'http://rr1---sn.googlevideo.com/videoplayback?pot=fixture'],
    ['a non-googlevideo host', 'https://example.com/videoplayback?pot=fixture'],
    ['a lookalike host', 'https://googlevideo.com.example.com/videoplayback?pot=fixture'],
  ])('ignores %s', async (_label, streamUrl) => {
    reportRejectedPlaybackStream(track('youtube:ignored'), streamUrl)

    expect(await rejectedStreamSentFor('ignored')).toBeUndefined()
  })

  it('ignores YouTube tracks without a video id', async () => {
    reportRejectedPlaybackStream(track('youtube:'), rejectedUrl(''))

    expect(await rejectedStreamSentFor('')).toBeUndefined()
  })

  it('forgets the least recently reported videos beyond 16 entries', async () => {
    const videoIds = Array.from({ length: 17 }, (_, index) => `evict-${index}`)
    for (const videoId of videoIds.slice(0, 16)) {
      reportRejectedPlaybackStream(track(`youtube:${videoId}`), rejectedUrl(videoId))
    }
    // 重新上报会把这条视频挪到最新，下一次淘汰轮到 evict-1
    reportRejectedPlaybackStream(track('youtube:evict-0'), rejectedUrl('evict-0'))
    reportRejectedPlaybackStream(track('youtube:evict-16'), rejectedUrl('evict-16'))

    expect(await rejectedStreamSentFor('evict-1')).toBeUndefined()
    expect(await rejectedStreamSentFor('evict-0')).toBe(rejectedUrl('evict-0'))
    expect(await rejectedStreamSentFor('evict-2')).toBe(rejectedUrl('evict-2'))
    expect(await rejectedStreamSentFor('evict-16')).toBe(rejectedUrl('evict-16'))
  })
})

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

  it('a renamed track without a cid is looked up by the name it had before', async () => {
    const request = await requestOf(biliTrack({
      id: 'bilibili:BV1uVRiBXETe', syncPayload: { customName: 'Custom name', originalName: 'P2' },
    }))
    expect(request.hints).toMatchObject({ title: 'P2' })
  })
})

describe('music server songs', () => {
  const song = () => track('subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', 'subsonic')
  const answer = {
    url: 'https://neri-server.invalid/v1/11111111-1111-4111-8111-111111111111/stream/QWJD',
    details: {
      suffix: 'flac', mimeType: 'audio/flac', codecLabel: 'FLAC', bitrateKbps: 1411, sampleRateHz: 96_000,
      bitDepth: 24, channelCount: 2, durationMs: 200_000, size: 4_000,
    },
  }
  const requests = () => invokeMock.mock.calls.filter(([command]) => command === 'get_subsonic_audio_source')

  beforeEach(() => { invokeMock.mockReset() })

  it('plays the original file and reports its real format', async () => {
    invokeMock.mockResolvedValue(answer)
    const result = await new PlaybackUrlResolver(async () => {}).resolve(song(), settings)
    expect(result).toMatchObject({
      type: 'success', source: 'subsonic', url: answer.url, durationMs: 200_000, format: 'flac',
      cacheKey: 'subsonic-v1:11111111-1111-4111-8111-111111111111:QWJD-raw',
      audioInfo: { sampleRateHz: 96_000, bitDepth: 24, channelCount: 2, bitrateKbps: 1411 },
    })
    // 曲库登记的大小可能过期，播放不能拿它判断缓存完整
    expect(result).not.toHaveProperty('expectedContentLength', 4_000)
    // 歌曲编号区分大小写，必须原样交给后端
    expect(requests()[0][1]).toMatchObject({ trackId: song().id })
  })

  it('keeps the bitrate of high resolution PCM in kbps', async () => {
    invokeMock.mockResolvedValue({ ...answer, details: { ...answer.details, bitrateKbps: 18_432 } })
    const result = await new PlaybackUrlResolver(async () => {}).resolve(song(), settings)
    expect(result).toMatchObject({ bitrate: 18_432, audioInfo: { bitrateKbps: 18_432 } })
  })

  it('does not repeat a request the server has clearly refused', async () => {
    invokeMock.mockRejectedValue('API error: subsonic:forbidden')
    const result = await new PlaybackUrlResolver(async () => {}).resolve(song(), settings)
    expect(result).toMatchObject({ type: 'failure', reason: 'server_error', retryable: false })
    expect(requests()).toHaveLength(1)
  })

  it('stops asking a rate limiting server once the download was cancelled', async () => {
    vi.useFakeTimers()
    try {
      invokeMock.mockRejectedValue('API error: subsonic:rate_limited retry_after_ms=12000')
      let wanted = true
      const rejected = expect(resolveDownloadSource(song(), settings, () => wanted)).rejects.toThrow('rate_limited')
      await vi.advanceTimersByTimeAsync(12_000)
      expect(requests()).toHaveLength(2)

      wanted = false
      await vi.advanceTimersByTimeAsync(60_000)
      await rejected
      expect(requests()).toHaveLength(2)
    } finally {
      vi.useRealTimers()
    }
  })

  it('downloads an original file that only FFmpeg can decode, unless this machine lacks it', async () => {
    const url = answer.url.replace('/stream/', '/download/')
    invokeMock.mockResolvedValue({ url, details: { ...answer.details, suffix: 'opus', mimeType: 'audio/ogg', codecLabel: 'OPUS' } })
    setDecodableCodecs([])
    await expect(resolveDownloadSource(song(), settings)).rejects.toThrow('supported audio codec')
    setDecodableCodecs(['opus'])
    await expect(resolveDownloadSource(song(), settings)).resolves.toMatchObject({ url, expectedContentLength: 4_000 })
    setDecodableCodecs([])
  })

  it('tries again while the server is only unreachable', async () => {
    invokeMock.mockRejectedValueOnce('API error: subsonic:timeout').mockResolvedValue(answer)
    const result = await new PlaybackUrlResolver(async () => {}).resolve(song(), settings)
    expect(result.type).toBe('success')
    expect(requests()).toHaveLength(2)
  })
})
