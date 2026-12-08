import type { LyricLine } from '@/types/track'
import type { QqSongLyrics, QqSongLyricsArgs } from '@/modules/lyrics/lyricsFetch'
import {
  mapBackendLyrics,
  mergeParsedLyricsWithTranslations,
  toEditableLyricsText,
  toEditableRomanizationText,
  toEditableTranslationText,
} from '@/modules/lyrics/lyricsFormat'
import type { InfoSearchResult } from './types'

export interface SearchResultLyrics {
  lines: LyricLine[]
  rawLyric: string
  rawTranslated: string | null
  /** 换成了另一条时间轴的歌词时给出（null 清掉旧音译）；不给时保留已存的音译 */
  rawRomanized?: string | null
  /** 歌词不是来自结果所在平台时给出（QQ 结果换成了 AMLL 逐字歌词） */
  source?: string
}

/** 歌词来源标记: 对齐 Android MusicPlatform 枚举名, 其余平台名 Android 侧解析为 null 亦无害 */
export function lyricSourceForPlatform(source?: string | null): string {
  const key = String(source || '').toLowerCase()
  if (key.includes('netease')) return 'CLOUD_MUSIC'
  if (key.includes('qq')) return 'QQ_MUSIC'
  return key ? key.toUpperCase() : 'LOCAL_EDIT'
}

// 「获取歌曲信息」的搜索结果自带歌词时直接解析
export async function parseLyricsFromSearchResult(
  result: InfoSearchResult,
  parseLrc: (content: string) => Promise<unknown[]>,
): Promise<SearchResultLyrics | null> {
  if (result.synced_lyrics) {
    const rawLyric = String(result.synced_lyrics)
    const rawTranslated = result.translated_lyrics ? String(result.translated_lyrics) : null
    const parsed = await parseLrc(rawLyric)
    let parsedTranslations: unknown[] = []
    if (rawTranslated) {
      try {
        parsedTranslations = await parseLrc(rawTranslated)
      } catch {
        // 翻译解析失败不影响原文，按无翻译处理
      }
    }
    return {
      lines: mergeParsedLyricsWithTranslations(
        mapBackendLyrics(parsed),
        mapBackendLyrics(parsedTranslations),
      ),
      rawLyric,
      rawTranslated,
    }
  }

  if (result.plain_lyrics) {
    const rawLyric = String(result.plain_lyrics)
    const lines = rawLyric
      .split(/\r?\n/)
      .map((line: string) => line.trim())
      .filter(Boolean)
      .map((line: string, index: number) => ({
        startMs: index * 3000,
        durationMs: 3000,
        words: [] as LyricLine['words'],
        text: line,
        translation: undefined as string | undefined,
      }))
    return { lines, rawLyric, rawTranslated: null }
  }

  return null
}

/**
 * QQ 搜索只给元数据（对齐 Android），选中结果后才按 songmid 取歌词；
 * 后端给了 AMLL 逐字歌词就整份采用：QQ 翻译属于另一条时间轴不跟过去，AMLL 自带的翻译和音译要一起存下
 */
export async function loadQqSearchResultLyrics(
  result: InfoSearchResult,
  songMid: string,
  preferWordTimed: boolean,
  fetchQqSongLyrics: (args: QqSongLyricsArgs) => Promise<QqSongLyrics>,
  parseLrc: (content: string) => Promise<unknown[]>,
): Promise<SearchResultLyrics | null> {
  const fetched = await fetchQqSongLyrics({
    songMid,
    title: String(result.title || ''),
    artist: String(result.artist || ''),
    durationMs: Number(result.duration_ms) || 0,
    preferWordTimed,
  })
  const wordTimed = fetched.wordTimed.lines
  if (wordTimed.length) {
    return {
      lines: wordTimed,
      rawLyric: toEditableLyricsText(wordTimed),
      rawTranslated: toEditableTranslationText(wordTimed) || null,
      rawRomanized: toEditableRomanizationText(wordTimed) || null,
      source: lyricSourceForPlatform(fetched.wordTimed.source),
    }
  }
  return parseLyricsFromSearchResult(
    { synced_lyrics: fetched.lyric, translated_lyrics: fetched.translatedLyric },
    parseLrc,
  )
}
