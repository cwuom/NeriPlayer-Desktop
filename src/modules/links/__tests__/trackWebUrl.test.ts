import { describe, expect, it } from 'vitest'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { trackWebUrl } from '../trackWebUrl'

const urlOf = (id: string, syncPayload?: Record<string, unknown>) =>
  trackWebUrl({ ...normalizeTrack({ id, title: '歌', artist: '谁', album: '', durationMs: 1, source: id.split(':')[0] }), syncPayload } as never)

describe('the page of a song', () => {
  it('knows the pages of the built-in platforms', () => {
    expect(urlOf('netease:12')).toBe('https://music.163.com/song?id=12')
    expect(urlOf('youtube:abc')).toBe('https://music.youtube.com/watch?v=abc')
    expect(urlOf('bilibili:BV1xx411c7mD')).toBe('https://www.bilibili.com/video/BV1xx411c7mD')
  })

  it('opens the right part of a video, also when only its number is known', () => {
    expect(urlOf('bilibili:BV1xx411c7mD', { channelId: 'bilibili', audioId: 'BV1xx411c7mD', subAudioId: '34' })).toBe('https://www.bilibili.com/video/BV1xx411c7mD?cid=34')
    expect(urlOf('bilibili:170001')).toBe('https://www.bilibili.com/video/av170001')
  })

  it('knows a video that came from a shared playlist', () => {
    expect(urlOf('bilibili:x', { audio_id: 'BV1xx411c7mD:34' })).toBe('https://www.bilibili.com/video/BV1xx411c7mD')
    expect(urlOf('bilibili:')).toBe('')
  })

  it('has none for files and servers', () => {
    expect([urlOf('local:/music/a.flac'), urlOf('subsonic:home:1')]).toEqual(['', ''])
  })
})
