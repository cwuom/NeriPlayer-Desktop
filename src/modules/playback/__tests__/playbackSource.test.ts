import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import {
  PlaybackUrlResolver,
  reportRejectedPlaybackStream,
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
