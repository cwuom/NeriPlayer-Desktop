import { describe, expect, it } from 'vitest'
import { lyricLrcFileName } from '../lrcExport'

const name = (title: string, audioUrl = '', source = 'netease') => lyricLrcFileName({ title, audioUrl, source })

describe('lyricLrcFileName', () => {
  it('uses the song name without characters a file name cannot have', () => {
    expect(name('歌')).toBe('歌.lrc')
    expect(name(' AC/DC: "live"? ')).toBe('AC-DC- -live.lrc')
    expect(name('a\nb')).toBe('a-b.lrc')
    expect(name('...')).toBe('lyrics.lrc')
  })

  it('uses the name of a local file, so the lyrics are found next to it', () => {
    expect(name('Title', '/music/01. Song.flac', 'local')).toBe('01. Song.lrc')
    expect(name('Title', 'D:\\music\\Song.mp3', 'local')).toBe('Song.lrc')
    expect(name('Title', '', 'local')).toBe('Title.lrc')
    expect(name('Title', 'https://example.test/stream.mp3')).toBe('Title.lrc')
  })
})
