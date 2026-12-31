import { describe, expect, it } from 'vitest'
import { lyricUserOffsetStorageKey, recordedLyricOffsetKey } from '../lyricOffsetKey'

describe('lyric offset keys', () => {
  it('uses the song id, or the playlist key without one', () => {
    expect(lyricUserOffsetStorageKey({ id: 'netease:1' })).toBe('netease:1')
    expect(lyricUserOffsetStorageKey({ id: '', playlistKey: 'k' })).toBe('k')
    expect(lyricUserOffsetStorageKey(null)).toBe('')
  })

  it('adds the cid of a video part once it is known', () => {
    const album = 'Bilibili|11|BV1'
    expect(lyricUserOffsetStorageKey({ id: 'bilibili:170001', album })).toBe('bilibili:170001:11')
    expect(lyricUserOffsetStorageKey({ id: 'bilibili:170001', syncPayload: { subAudioId: '11' } })).toBe('bilibili:170001:11')
    expect(lyricUserOffsetStorageKey({ id: 'bilibili:170001:11', album })).toBe('bilibili:170001:11')
    expect(lyricUserOffsetStorageKey({ id: 'bilibili:170001', album: 'Bilibili' })).toBe('bilibili:170001')
  })

  it('takes a record of the whole video for a part only when no other part has its own', () => {
    const video = { 'bilibili:170001': 200 }
    expect(recordedLyricOffsetKey(video, 'bilibili:170001:11')).toBe('bilibili:170001')
    expect(recordedLyricOffsetKey({ ...video, 'bilibili:170001:22': 1 }, 'bilibili:170001:11')).toBeUndefined()
    expect(recordedLyricOffsetKey({ ...video, 'bilibili:1700012:22': 1 }, 'bilibili:170001:11')).toBe('bilibili:170001')
    expect(recordedLyricOffsetKey(video, 'bilibili:170001')).toBe('bilibili:170001')
    expect(recordedLyricOffsetKey(video, 'netease:1')).toBeUndefined()
  })
})
