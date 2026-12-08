import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import type { LyricLine } from '@/types/track'
import {
  filterLyricCreditMetadataLines,
  hasWordTimedEntries,
  lyricLineToLrc,
  lyricLineToYrc,
  mergeParsedLyricsWithRomanization,
  mergeParsedLyricsWithTranslations,
  resolveStoredLyricStateFromPayload,
  resolveStoredLyricText,
  toEditableLyricsText,
  withUpdatedLyricsPayload,
} from '@/modules/lyrics/lyricsFormat'

const wordLine: LyricLine = {
  startMs: 10000,
  durationMs: 2000,
  text: '你好',
  words: [
    { startMs: 10000, durationMs: 500, text: '你' },
    { startMs: 10500, durationMs: 500, text: '好' },
  ],
}

const plainLine: LyricLine = {
  startMs: 12000,
  durationMs: 3000,
  text: '世界',
  words: [],
}

const EXPECTED_YRC = '[10000,2000](10000,500,0)你(10500,500,0)好'

function buildMatchedPayload(): Record<string, unknown> {
  return withUpdatedLyricsPayload(
    { matchedLyric: 'old', name: 'song' },
    lyricLineToYrc(wordLine),
    null,
    'NETEASE',
  )
}

describe('lyric line export', () => {
  it('detects word-timed entries', () => {
    expect(hasWordTimedEntries([wordLine])).toBe(true)
    expect(hasWordTimedEntries([plainLine])).toBe(false)
  })

  it('exports word-timed lines as YRC and plain lines as LRC', () => {
    expect(lyricLineToYrc(wordLine)).toBe(EXPECTED_YRC)
    expect(lyricLineToLrc(plainLine, plainLine.text)).toMatch(/^\[00:12\.00\]世界$/)
  })
})

describe('toEditableLyricsText', () => {
  it('writes mixed lyrics entirely as YRC so parse_auto keeps plain lines', () => {
    const editable = toEditableLyricsText([wordLine, plainLine])
    expect(editable).toMatch(/\[10000,2000\]/)
    expect(editable).toMatch(/\[12000,3000\]世界/)
    expect(editable).not.toMatch(/\[00:12\.00\]/)
  })

  it('writes lyrics without word timing as LRC', () => {
    expect(toEditableLyricsText([plainLine])).toMatch(/^\[00:12\.00\]世界$/)
  })
})

describe('withUpdatedLyricsPayload', () => {
  it('stores the new lyric, keeps the original and records the source', () => {
    const payload = buildMatchedPayload()
    expect(payload.matchedLyric).toBe(EXPECTED_YRC)
    expect(payload.originalLyric).toBe('old')
    expect(payload.matchedLyricSource).toBe('NETEASE')
    expect(resolveStoredLyricText(payload)).toBe(EXPECTED_YRC)
  })

  it('marks the payload with the CURRENT sync metadata version', () => {
    expect(buildMatchedPayload().syncMetadataVersion).toBe(1)
  })

  it('writes an empty string when lyrics are intentionally cleared and keeps the original', () => {
    const cleared = withUpdatedLyricsPayload(buildMatchedPayload(), null, null, null)
    expect(cleared.matchedLyric).toBe('')
    expect(cleared.originalLyric).toBe('old')
    expect(resolveStoredLyricStateFromPayload(cleared).kind).toBe('cleared')
    expect(resolveStoredLyricText(cleared)).toBe('')
  })
})

describe('resolveStoredLyricStateFromPayload', () => {
  it('reports absent when neither matched nor original lyrics exist', () => {
    expect(resolveStoredLyricStateFromPayload({ name: 'x' }).kind).toBe('absent')
    expect(resolveStoredLyricText({ name: 'x' })).toBe(null)
  })

  it('falls back to the original lyric when matched is missing', () => {
    expect(resolveStoredLyricStateFromPayload({ originalLyric: '[00:01.00]a' }).kind).toBe(
      'present',
    )
  })
})

describe('filterLyricCreditMetadataLines', () => {
  const shownTexts = (texts: string[]) => filterLyricCreditMetadataLines(
    texts.map((text, index) => ({ startMs: index * 1000, durationMs: 1000, text, words: [] })),
  ).map(line => line.text)

  it('drops notices and promotions that sit between lyric lines', () => {
    expect(shownTexts(['第一句', '纯音乐，请欣赏', '酷狗音乐 就是歌多', '第三句'])).toEqual(['第一句', '第三句'])
  })

  it('keeps a lone notice or promotion so the lyric page is not emptied', () => {
    expect(shownTexts(['纯音乐，请欣赏'])).toEqual(['纯音乐，请欣赏'])
    expect(shownTexts(['酷狗音乐 就是歌多'])).toEqual(['酷狗音乐 就是歌多'])
    expect(shownTexts(['作曲：张三', '纯音乐，请欣赏'])).toEqual(['纯音乐，请欣赏'])
  })

  it('still drops role credits even when they are also notices and nothing else is left', () => {
    expect(shownTexts(['作曲：张三', '版权所有：某唱片公司'])).toEqual([])
  })

  it('keeps a lone notice instead of the song title line that is removed afterwards', () => {
    const track = { title: 'Song', artist: 'Artist' }
    const shown = (texts: string[]) => filterLyricCreditMetadataLines(
      texts.map((text, index) => ({ startMs: index * 1000, durationMs: 1000, text, words: [] })), track,
    ).map(line => line.text)
    expect(shown(['Song - Artist', '纯音乐，请欣赏'])).toEqual(['纯音乐，请欣赏'])
    expect(shown(['Song - Artist', '纯音乐，请欣赏', '正文一', '正文二'])).toEqual(['正文一', '正文二'])
  })
})

describe('secondary lyric alignment around notices', () => {
  const timed = (rows: Array<[number, string]>): LyricLine[] =>
    rows.map(([startMs, text]) => ({ startMs, durationMs: 2000, text, words: [] }))

  it('drops the romanization and translation that belong to a removed promotion', () => {
    const original = timed([[0, '酷狗音乐 就是歌多'], [2000, '你好'], [4000, '再见']])
    const romanized = mergeParsedLyricsWithRomanization(
      original, timed([[0, 'ku gou yin yue jiu shi ge duo'], [2000, 'ni hao'], [4000, 'zai jian']]),
    )
    expect(romanized.map(line => line.roman)).toEqual([undefined, 'ni hao', 'zai jian'])
    const translated = mergeParsedLyricsWithTranslations(
      original, timed([[0, 'Kugou Music has every song'], [2000, 'Hello'], [4000, 'Goodbye']]),
    )
    expect(translated.map(line => line.translation)).toEqual([undefined, 'Hello', 'Goodbye'])
  })

  it('still gives the secondary line to lyrics sharing the promotion timestamp', () => {
    const original = timed([[0, '酷狗音乐 就是歌多'], [0, '你好']])
    expect(mergeParsedLyricsWithRomanization(original, timed([[0, 'ni hao']])).map(line => line.roman))
      .toEqual([undefined, 'ni hao'])
  })

  it('drops only the promotion own secondary line when it shares a timestamp with lyrics', () => {
    const romans = (original: Array<[number, string]>, roman: Array<[number, string]>) =>
      mergeParsedLyricsWithRomanization(timed(original), timed(roman)).map(line => line.roman)
    expect(romans(
      [[0, '酷狗音乐 就是歌多'], [0, '你好'], [2000, '再见']],
      [[0, 'ku gou yin yue jiu shi ge duo'], [0, 'ni hao'], [2000, 'zai jian']],
    )).toEqual([undefined, 'ni hao', 'zai jian'])
    expect(romans(
      [[0, '你好'], [0, '酷狗音乐 就是歌多'], [2000, '再见']],
      [[0, 'ni hao'], [0, 'ku gou yin yue jiu shi ge duo'], [2000, 'zai jian']],
    )).toEqual(['ni hao', undefined, 'zai jian'])
    expect(romans(
      [[0, '你好'], [0, '酷狗音乐 就是歌多'], [0, '未经许可，不得翻唱'], [2000, '再见']],
      [[0, 'ni hao'], [0, 'ku gou yin yue jiu shi ge duo'], [2000, 'zai jian']],
    )).toEqual(['ni hao', undefined, undefined, 'zai jian'])

    const translated = mergeParsedLyricsWithTranslations(
      timed([[0, '未经许可，不得翻唱或使用'], [0, '你好'], [2000, '再见']]),
      timed([[0, '//'], [0, 'Hello'], [2000, 'Goodbye']]),
    )
    expect(translated.map(line => line.translation)).toEqual([undefined, 'Hello', 'Goodbye'])
  })

  it('keeps an early translation track on the next verse after a lone promotion', () => {
    const translations = (original: Array<[number, string]>, translation: Array<[number, string]>) =>
      mergeParsedLyricsWithTranslations(timed(original), timed(translation)).map(line => line.translation)
    expect(translations(
      [[0, '酷狗音乐 就是歌多'], [1000, 'Hello'], [3000, 'World']],
      [[0, '你好'], [2000, '世界']],
    )).toEqual([undefined, '你好', '世界'])
    expect(translations(
      [[0, '酷狗音乐 就是歌多'], [2000, '你好'], [4000, '再见']],
      [[0, 'Kugou Music has every song'], [2500, 'Hello'], [4500, 'Goodbye']],
    )).toEqual([undefined, 'Hello', 'Goodbye'])
  })

  it('pairs notices by secondary positions from before credit lines were removed', () => {
    const translated = mergeParsedLyricsWithTranslations(
      timed([[0, '酷狗音乐 就是歌多'], [0, '你好'], [0, '未经许可，不得翻唱或使用'], [0, '再见']]),
      timed([[0, 'Kugou Music has every song'], [0, 'Hello'], [0, '未经许可，不得翻唱或使用'], [0, 'Goodbye']]),
    )
    expect(translated.map(line => line.translation)).toEqual([undefined, 'Hello', undefined, 'Goodbye'])
  })

  it('aligns a longer secondary group by its tail when picking the notice counterpart', () => {
    const translated = mergeParsedLyricsWithTranslations(
      timed([[0, '你好'], [0, '酷狗音乐 就是歌多'], [2000, '再见']]),
      timed([[0, '作词：某人'], [0, 'Hello'], [0, 'Kugou Music has every song'], [2000, 'Goodbye']]),
    )
    expect(translated.map(line => line.translation)).toEqual(['Hello', undefined, 'Goodbye'])
  })

  it('keeps original credit positions when the secondary group still has their slots', () => {
    const translations = (original: Array<[number, string]>, translation: Array<[number, string]>) =>
      mergeParsedLyricsWithTranslations(timed(original), timed(translation)).map(line => line.translation)
    expect(translations(
      [[0, '酷狗音乐 就是歌多'], [0, '作词：某人'], [0, '你好'], [2000, '再见']],
      [[0, 'Kugou Music has every song'], [0, '作词：某人'], [0, 'Hello'], [2000, 'Goodbye']],
    )).toEqual([undefined, undefined, 'Hello', 'Goodbye'])
    expect(translations(
      [[0, '你好'], [0, '酷狗音乐 就是歌多'], [0, '作词：某人'], [2000, '再见']],
      [[0, 'Hello'], [0, 'Kugou Music has every song'], [0, '作词：某人'], [2000, 'Goodbye']],
    )).toEqual(['Hello', undefined, undefined, 'Goodbye'])
    expect(translations(
      [[0, '酷狗音乐 就是歌多'], [0, '作词：某人'], [0, '你好'], [2000, '再见']],
      [[0, 'Kugou Music has every song'], [0, 'Hello'], [2000, 'Goodbye']],
    )).toEqual([undefined, undefined, 'Hello', 'Goodbye'])
  })

  it('lets lines receive their secondary text when every original line is a notice', () => {
    const original = timed([[0, '纯音乐，请欣赏']])
    expect(mergeParsedLyricsWithTranslations(original, timed([[0, 'Instrumental, enjoy']])).map(line => line.translation))
      .toEqual(['Instrumental, enjoy'])
  })
})

describe('NowPlaying lyric editing source contract', () => {
  const nowPlaying = readFileSync(
    new URL('../../../components/NowPlaying.vue', import.meta.url),
    'utf8',
  )

  it('uses the shared lyric format helpers', () => {
    expect(nowPlaying).toMatch(/parse_lrc_content/)
    expect(nowPlaying).toMatch(/toEditableLyricsText/)
    expect(nowPlaying).toMatch(/resolveStoredLyricStateFromPayload|resolveStoredLyricText/)
    expect(nowPlaying).toMatch(/withUpdatedLyricsPayload/)
    expect(nowPlaying).toMatch(/commitLyricsToTrack|persistTrackSyncPayload/)
  })
})
