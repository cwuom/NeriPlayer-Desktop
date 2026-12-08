import { describe, expect, it, vi } from 'vitest'
import type { QqSongLyrics } from '@/modules/lyrics/lyricsFetch'
import { loadQqSearchResultLyrics, lyricSourceForPlatform, parseLyricsFromSearchResult } from '../searchResultLyrics'

describe('lyricSourceForPlatform', () => {
  it('uses the Android platform names for NetEase and QQ', () => {
    expect(lyricSourceForPlatform('netease')).toBe('CLOUD_MUSIC')
    expect(lyricSourceForPlatform('NetEase Cloud')).toBe('CLOUD_MUSIC')
    expect(lyricSourceForPlatform('qq')).toBe('QQ_MUSIC')
  })

  it('upper-cases other platforms and marks unknown sources as local edits', () => {
    expect(lyricSourceForPlatform('lrclib')).toBe('LRCLIB')
    expect(lyricSourceForPlatform('')).toBe('LOCAL_EDIT')
    expect(lyricSourceForPlatform(null)).toBe('LOCAL_EDIT')
  })
})

describe('parseLyricsFromSearchResult', () => {
  it('parses synced lyrics and merges their translation', async () => {
    const parseLrc = vi.fn(async (content: string) => content === 'original'
      ? [{ start_ms: 1000, duration_ms: 500, text: '你好', words: [] }]
      : [{ start_ms: 1000, duration_ms: 500, text: 'hello', words: [] }])
    const parsed = await parseLyricsFromSearchResult(
      { synced_lyrics: 'original', translated_lyrics: 'translated' },
      parseLrc,
    )
    expect(parseLrc.mock.calls.map(([content]) => content)).toEqual(['original', 'translated'])
    expect(parsed?.rawLyric).toBe('original')
    expect(parsed?.rawTranslated).toBe('translated')
    expect(parsed?.lines).toHaveLength(1)
    expect(parsed?.lines[0]).toMatchObject({ startMs: 1000, text: '你好', translation: 'hello' })
  })

  it('keeps the original lyric when only the translation fails to parse', async () => {
    const parseLrc = vi.fn(async (content: string) => {
      if (content === 'broken') throw new Error('bad translation')
      return [{ start_ms: 0, duration_ms: 1000, text: 'line', words: [] }]
    })
    const parsed = await parseLyricsFromSearchResult({ synced_lyrics: 'ok', translated_lyrics: 'broken' }, parseLrc)
    expect(parsed?.lines.map(line => line.text)).toEqual(['line'])
    expect(parsed?.rawTranslated).toBe('broken')
  })

  it('spreads plain lyrics three seconds apart without calling the parser', async () => {
    const parseLrc = vi.fn(async () => [])
    const parsed = await parseLyricsFromSearchResult({ plain_lyrics: ' first \r\n\nsecond ' }, parseLrc)
    expect(parseLrc).not.toHaveBeenCalled()
    expect(parsed).toEqual({
      lines: [
        { startMs: 0, durationMs: 3000, words: [], text: 'first', translation: undefined },
        { startMs: 3000, durationMs: 3000, words: [], text: 'second', translation: undefined },
      ],
      rawLyric: ' first \r\n\nsecond ',
      rawTranslated: null,
    })
  })

  it('returns null when the result carries no lyrics', async () => {
    expect(await parseLyricsFromSearchResult({ title: 'song' }, vi.fn(async () => []))).toBeNull()
  })
})

describe('loadQqSearchResultLyrics', () => {
  const result = { id: 'qq:mid', source: 'qq', title: '歌名', artist: 'A / B', duration_ms: 200_000 }
  const parseLrc = vi.fn(async (content: string) => [{ start_ms: 1000, duration_ms: 500, text: content, words: [] }])

  it('fetches the selected song and keeps the QQ lyric with its translation', async () => {
    const fetchQq = vi.fn(async (): Promise<QqSongLyrics> => ({
      lyric: '原文', translatedLyric: '翻译', wordTimed: { source: null, lines: [] },
    }))

    const loaded = await loadQqSearchResultLyrics(result, 'mid', false, fetchQq, parseLrc)

    expect(fetchQq).toHaveBeenCalledWith({
      songMid: 'mid', title: '歌名', artist: 'A / B', durationMs: 200_000, preferWordTimed: false,
    })
    expect(loaded?.rawLyric).toBe('原文')
    expect(loaded?.rawTranslated).toBe('翻译')
    expect(loaded?.source).toBeUndefined()
    expect(loaded?.lines[0]).toMatchObject({ text: '原文', translation: '翻译' })
  })

  it('uses AMLL word timing as a whole without the QQ translation', async () => {
    const lines = [{
      startMs: 1000, durationMs: 1000, text: '歌词', translation: undefined,
      words: [{ startMs: 1000, durationMs: 1000, text: '歌词' }],
    }]
    const fetchQq = vi.fn(async (): Promise<QqSongLyrics> => ({
      lyric: null, translatedLyric: null, wordTimed: { source: 'amll_ttml', lines },
    }))

    const loaded = await loadQqSearchResultLyrics(result, 'mid', true, fetchQq, parseLrc)

    expect(loaded).toEqual({
      lines, rawLyric: '[1000,1000](1000,1000,0)歌词', rawTranslated: null, rawRomanized: null, source: 'AMLL_TTML',
    })
  })

  it('keeps the translation and romanization that come with the AMLL lyrics so they survive a reload', async () => {
    const lines = [{
      startMs: 1000, durationMs: 1000, text: '歌词', translation: 'lyric', roman: 'ge ci',
      words: [{ startMs: 1000, durationMs: 1000, text: '歌词' }],
    }]
    const fetchQq = vi.fn(async (): Promise<QqSongLyrics> => ({
      lyric: '原文', translatedLyric: 'QQ 翻译', wordTimed: { source: 'amll_ttml', lines },
    }))

    const loaded = await loadQqSearchResultLyrics(result, 'mid', true, fetchQq, parseLrc)

    expect(loaded?.rawTranslated).toBe('[00:01.00]lyric')
    expect(loaded?.rawRomanized).toBe('[00:01.00]ge ci')
    expect(loaded?.lines).toBe(lines)
  })

  it('reports no lyrics when QQ has neither lyric nor word timing', async () => {
    const fetchQq = vi.fn(async (): Promise<QqSongLyrics> => ({
      lyric: null, translatedLyric: null, wordTimed: { source: null, lines: [] },
    }))

    expect(await loadQqSearchResultLyrics(result, 'mid', true, fetchQq, parseLrc)).toBeNull()
  })
})
