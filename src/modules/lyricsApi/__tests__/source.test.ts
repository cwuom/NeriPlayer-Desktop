import { describe, expect, it } from 'vitest'
import { isLyricsApiPort, normalizeLyricsApiPort } from '@/modules/lyricsApi/port'
import { describeLyricSource } from '@/modules/lyricsApi/source'

describe('lyrics API labels and port', () => {
  it('names every spelling of a source the same way', () => {
    expect(describeLyricSource('CLOUD_MUSIC')).toEqual({ source: 'netease', sourceName: 'NetEase Cloud Music' })
    expect(describeLyricSource('amll_ttml')).toEqual({ source: 'amll_ttml', sourceName: 'AMLL TTML DB' })
    expect(describeLyricSource('local_edit')).toEqual({ source: 'localedit', sourceName: 'Edited' })
  })

  it('leaves unknown sources empty', () => {
    for (const source of [null, '', 'constructor', 'something-new']) {
      expect(describeLyricSource(source)).toEqual({ source: '', sourceName: '' })
    }
  })

  it('accepts only ports that can be opened without special rights', () => {
    expect([1024, 47832, 65535].every(isLyricsApiPort)).toBe(true)
    for (const port of [0, 80, 1023, 65536, 2000.5, Number.NaN]) {
      expect(isLyricsApiPort(port)).toBe(false)
      expect(normalizeLyricsApiPort(port)).toBe(47832)
    }
  })
})
