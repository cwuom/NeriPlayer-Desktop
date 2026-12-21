// 每日推荐二级页的数据：推荐理由与历史日推（对齐 Android NeteaseDailyRecommend）
import type { TrackInfo } from '@/types/track'
import { normalizeHomeSection } from '@/modules/library/neteaseHome'
import { asArray, asRecord, dig } from '@/utils/json'

/** 一天的日推：歌曲和每首歌的推荐理由（键是曲目 id，没有理由的歌不在表里） */
export interface DailyRecommendPage {
  songs: TrackInfo[]
  reasons: Record<string, string>
}

const DATE_PATTERN = /^\d{4}-\d{2}-\d{2}$/

/**
 * 理由有两处来源：data.recommendReasons 按 songId 给出，部分账号只在歌曲对象上带
 * reason / recommendReason。前者优先，后者补缺
 */
export function parseDailyReasons(raw: unknown): Record<string, string> {
  const reasons: Record<string, string> = {}
  const put = (songId: unknown, ...values: unknown[]) => {
    const key = `netease:${String(songId)}`
    const text = values.map(value => (typeof value === 'string' ? value.trim() : '')).find(Boolean)
    if (Number(songId) > 0 && text && text !== 'null') reasons[key] ??= text
  }
  for (const item of asArray(dig(raw, 'data', 'recommendReasons'))) put(dig(item, 'songId'), dig(item, 'reason'))
  const songs = asArray(dig(raw, 'data', 'dailySongs') ?? dig(raw, 'data', 'songs'))
  for (const song of songs) put(dig(song, 'id'), dig(song, 'reason'), dig(song, 'recommendReason'))
  return reasons
}

export function parseDailyPage(raw: unknown, limit: number): DailyRecommendPage {
  return { songs: normalizeHomeSection(raw, 'songs', limit).songs, reasons: parseDailyReasons(raw) }
}

/** 历史日推的可选日期，新的在前。非会员账号不回 200，当作没有历史而不是错误：入口直接不显示 */
export function parseDailyHistoryDates(raw: unknown): string[] {
  if (Number(asRecord(raw)?.code) !== 200) return []
  const dates = asArray(dig(raw, 'data', 'dates'))
    .map(date => String(date ?? '').trim())
    .filter(date => DATE_PATTERN.test(date))
  return [...new Set(dates)].sort().reverse()
}

/** `2026-12-15` 显示成 `12/15` */
export function dailyDateLabel(date: string): string {
  const [, month, day] = date.split('-').map(Number)
  return `${month}/${day}`
}
