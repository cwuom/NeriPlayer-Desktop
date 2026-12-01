export type HotPlaylistPeriod = 'week' | 'month'

export const HOT_PLAYLIST_PERIODS: readonly HotPlaylistPeriod[] = ['week', 'month']

// 对齐 Android hotPlaybackStatsQuery：周榜累计 10 分钟、月榜 30 分钟才算「热点」，挡掉试听几秒就切走的歌
const MINIMUM_LISTEN_MS: Record<HotPlaylistPeriod, number> = {
  week: 10 * 60_000,
  month: 30 * 60_000,
}

/** 热点只用到统计记录的这几个字段；modules 层不依赖 stores，按结构匹配 TrackStat */
export interface HotPlaylistStat {
  identityKey: string
  playCount: number
  totalListenMs: number
  lastPlayedAt: number
}

export interface HotPlaylist<T extends HotPlaylistStat = HotPlaylistStat> {
  period: HotPlaylistPeriod
  tracks: T[]
  totalPlayCount: number
}

export function isHotPlaylistPeriod(value: unknown): value is HotPlaylistPeriod {
  return value === 'week' || value === 'month'
}

/** 按播放次数 → 收听时长 → 最近播放 → 身份键排序，与 Android 热点歌单的排序一致 */
export function buildHotPlaylist<T extends HotPlaylistStat>(summary: { items: T[] }, period: HotPlaylistPeriod): HotPlaylist<T> {
  const minimum = MINIMUM_LISTEN_MS[period]
  const tracks = summary.items
    .filter(stat => stat.playCount > 0 && stat.totalListenMs >= minimum)
    .sort((a, b) =>
      b.playCount - a.playCount
      || b.totalListenMs - a.totalListenMs
      || b.lastPlayedAt - a.lastPlayedAt
      || a.identityKey.localeCompare(b.identityKey))
  return {
    period,
    tracks,
    totalPlayCount: tracks.reduce((sum, stat) => sum + stat.playCount, 0),
  }
}
