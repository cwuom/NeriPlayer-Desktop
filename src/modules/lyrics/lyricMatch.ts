// 歌词「匹配」：按所选平台搜候选歌词（后端 match_lyrics 打分排序，对齐 Android EditableLyricsMatcher）
import { Channel, invoke } from '@tauri-apps/api/core'
import type { LyricLine } from '@/types/track'
import type { LyricOffsetSource } from './lyricOffset'
import { mapBackendLyrics } from './lyricsFormat'
import { extractQuotedSongTitle } from './lyricSearchTitle'

/** 平台按 Android 匹配面板的顺序排列 */
export const LYRIC_MATCH_SOURCES = ['kugou', 'netease', 'qq', 'lrclib', 'amll_ttml', 'youtube_music'] as const
export type LyricMatchSource = typeof LYRIC_MATCH_SOURCES[number]
export type LyricMatchConfidence = 'high' | 'medium' | 'low'
export type LyricMatchFormat = 'lrc' | 'yrc' | 'ttml' | 'plain'

export interface LyricMatchResult {
  id: string
  source: LyricMatchSource
  title: string
  artist: string
  album: string
  durationMs: number
  format: LyricMatchFormat
  score: number
  durationDeltaMs: number | null
  confidence: LyricMatchConfidence
  wordTimed: boolean
  hasTranslation: boolean
  hasRomanization: boolean
  /** 候选在来源平台上的封面（QQ 音乐、网易云、YouTube Music），其余平台为 null */
  coverUrl: string | null
  lines: LyricLine[]
}

export interface LyricMatchRequest {
  keyword: string
  title: string
  artist: string
  album?: string
  durationMs: number
  preferWordTimed: boolean
  sources: LyricMatchSource[]
}

/** 对齐 Android defaultEditableLyricMatchSources：YouTube 曲目默认不查 AMLL，改查 QQ 和 LRCLIB；YouTube Music 都不默认勾选 */
export function defaultLyricMatchSources(playbackSource?: string | null): LyricMatchSource[] {
  return playbackSource === 'youtube'
    ? ['kugou', 'netease', 'qq', 'lrclib']
    : ['kugou', 'netease', 'amll_ttml']
}

/** 标题带书名号时用其中的歌名；原标题仍作为后端 search_queries 的「歌名 歌手」「歌名」兜底搜索词 */
export function defaultLyricMatchKeyword(title?: string | null, artist?: string | null): string {
  return [extractQuotedSongTitle(title) ?? title, artist].map(value => (value || '').trim()).filter(Boolean).join(' ')
}

/**
 * 交给后端打分、兜底搜索的歌名：非网易云、QQ 曲目标题带书名号时用其中的歌名。
 * 整段视频标题既搜不到，也会把正确候选的标题分压到门槛以下
 */
export function lyricMatchTitle(title: string, playbackSource?: string | null): string {
  if (playbackSource === 'netease' || playbackSource === 'qq') return title
  return extractQuotedSongTitle(title) ?? title
}

function isSource(value: unknown): value is LyricMatchSource {
  return (LYRIC_MATCH_SOURCES as readonly unknown[]).includes(value)
}

const FORMATS: readonly LyricMatchFormat[] = ['lrc', 'yrc', 'ttml', 'plain']
const CONFIDENCES: readonly LyricMatchConfidence[] = ['high', 'medium', 'low']

/** 后端结果逐项校验；歌词行映射成前端字段，没有歌词行的丢掉 */
export function normalizeLyricMatchResults(raw: unknown): LyricMatchResult[] {
  if (!Array.isArray(raw)) return []
  const results: LyricMatchResult[] = []
  for (const value of raw) {
    if (!value || typeof value !== 'object' || !isSource(value.source)) continue
    const lines = mapBackendLyrics(value.lines).filter(line => line.text.trim() || line.words.length)
    if (!lines.length) continue
    const delta = Number(value.durationDeltaMs)
    results.push({
      id: String(value.id ?? ''),
      source: value.source,
      title: String(value.title ?? ''),
      artist: String(value.artist ?? ''),
      album: String(value.album ?? ''),
      durationMs: Math.max(0, Number(value.durationMs) || 0),
      format: FORMATS.includes(value.format) ? value.format : 'lrc',
      score: Number(value.score) || 0,
      durationDeltaMs: value.durationDeltaMs == null || !Number.isFinite(delta) ? null : delta,
      confidence: CONFIDENCES.includes(value.confidence) ? value.confidence : 'low',
      wordTimed: Boolean(value.wordTimed),
      hasTranslation: Boolean(value.hasTranslation),
      hasRomanization: Boolean(value.hasRomanization),
      coverUrl: typeof value.coverUrl === 'string' && value.coverUrl.trim() ? value.coverUrl : null,
      lines,
    })
  }
  return results
}

export async function matchLyrics(
  request: LyricMatchRequest,
  onResults?: (results: LyricMatchResult[]) => void,
): Promise<LyricMatchResult[]> {
  const channel = new Channel<unknown>(raw => onResults?.(normalizeLyricMatchResults(raw)))
  try {
    return normalizeLyricMatchResults(await invoke('match_lyrics', { request, onResults: channel }))
  } finally {
    // 大快照可能晚于最终响应到达，结束后不再采纳增量
    channel.onmessage = () => {}
  }
}

/** 写回 syncPayload 的 matchedLyricSource，与偏移来源、Android MusicPlatform 一致 */
export function lyricMatchSourceTag(source: LyricMatchSource): string {
  switch (source) {
    case 'netease': return 'CLOUD_MUSIC'
    case 'qq': return 'QQ_MUSIC'
    // 与自动取到的 YouTube 原生歌词同一来源名
    case 'youtube_music': return 'YOUTUBE'
    default: return source.toUpperCase()
  }
}

/** 换歌词时判断偏移是否作废用的来源：YouTube Music 和 Android 一样没有单独的默认偏移 */
export function lyricMatchOffsetSource(source: LyricMatchSource): LyricOffsetSource | 'none' {
  return source === 'youtube_music' ? 'none' : source
}

export function formatMatchDuration(ms: number): string {
  if (!(ms > 0)) return ''
  const total = Math.round(ms / 1000)
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, '0')}`
}

/** 时长差：10 秒内保留一位小数 */
export function formatMatchDelta(ms: number): string {
  const seconds = Math.abs(ms) / 1000
  return `${seconds < 10 ? seconds.toFixed(1) : Math.round(seconds)}s`
}
