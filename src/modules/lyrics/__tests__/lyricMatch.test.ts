import { describe, expect, it } from 'vitest'
import { lyricMatchSourceTag } from '@/modules/lyrics/lyricMatch'

describe('lyricMatchSourceTag', () => {
  it('uses the Android MusicPlatform names for NetEase and QQ Music', () => {
    expect(lyricMatchSourceTag('netease')).toBe('CLOUD_MUSIC')
    expect(lyricMatchSourceTag('qq')).toBe('QQ_MUSIC')
  })

  it('shares the YouTube native lyric source name for YouTube Music', () => {
    expect(lyricMatchSourceTag('youtube_music')).toBe('YOUTUBE')
  })

  it('upper-cases the remaining sources', () => {
    expect(lyricMatchSourceTag('kugou')).toBe('KUGOU')
    expect(lyricMatchSourceTag('lrclib')).toBe('LRCLIB')
    expect(lyricMatchSourceTag('amll_ttml')).toBe('AMLL_TTML')
  })
})
