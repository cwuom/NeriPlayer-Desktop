import { invoke } from '@tauri-apps/api/core'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { TrackInfo } from '@/types/track'
import { resolveBiliFavoriteFolderRefresh } from './biliFavoriteFolder'
import {
  playlistDetailCacheKey,
  readPlaylistDetailCache,
  removePlaylistDetailCache,
  writePlaylistDetailCache,
} from './playlistDetailCache'

/** 后端核对账号失败时错误里带的标记（与 recommend_cmd 的 BILI_WATCH_LATER_ACCOUNT_CHANGED 一致） */
export const BILI_WATCH_LATER_ACCOUNT_CHANGED = 'Bilibili watch later account changed'

export function isBiliWatchLaterAccountChanged(error: unknown): boolean {
  return String(error ?? '').includes(BILI_WATCH_LATER_ACCOUNT_CHANGED)
}

/** 已登录且拿到 mid 的 B 站账号；未登录或 mid 还没补齐时为 null */
export async function getBiliAccountMid(): Promise<number | null> {
  const mid = await invoke<unknown>('get_bili_account_mid')
  return typeof mid === 'number' && Number.isSafeInteger(mid) && mid > 0 ? mid : null
}

/** 稍后再看详情页：mediaId 是入口所属账号的 mid（对齐 Android biliWatchLaterPlaylist） */
export function biliWatchLaterRoute(accountMid: number) {
  return { name: 'bili-playlist', params: { mediaId: String(accountMid) }, query: { kind: 'watch_later' } }
}

interface RawWatchLaterLoad {
  tracks?: unknown
  missingPages?: unknown
  capped?: unknown
}

export interface BiliWatchLaterDetail {
  tracks: TrackInfo[]
  /** 有分页没拿到（多半是风控）：有缓存时 tracks 是缓存，没有时是这次拿到的部分 */
  incomplete: boolean
}

/**
 * 加载稍后再看（对齐 Android loadWatchLaterVideos）：缓存按账号存，读缓存之前先核对登录账号，
 * 免得切换账号后旧入口先显示上一个账号的列表；后端在请求前后再各核对一次。
 * 账号对不上时抛出带 BILI_WATCH_LATER_ACCOUNT_CHANGED 的错误；isCurrent 变为 false 时放弃并返回 null
 */
export async function loadBiliWatchLater(
  accountMid: number,
  isCurrent: () => boolean,
  showCached: (tracks: TrackInfo[]) => void,
): Promise<BiliWatchLaterDetail | null> {
  const activeMid = await getBiliAccountMid()
  if (!isCurrent()) return null
  if (activeMid !== accountMid) throw new Error(BILI_WATCH_LATER_ACCOUNT_CHANGED)
  const cacheKey = playlistDetailCacheKey('bilibili-watch-later', accountMid)
  const cached = await readPlaylistDetailCache(cacheKey)
  if (!isCurrent()) return null
  if (cached) showCached(cached.tracks)

  const loaded = await invoke<RawWatchLaterLoad>('get_bili_watch_later', { expectedMid: accountMid })
  if (!isCurrent()) return null
  const refresh = resolveBiliFavoriteFolderRefresh({
    unchanged: false,
    tracks: Array.isArray(loaded.tracks) ? loaded.tracks.map(normalizeTrack) : [],
    missingPages: Number(loaded.missingPages) || 0,
    capped: loaded.capped === true,
  }, cached?.tracks ?? null)
  // 缺页或被上限截断时不写缓存，原来的完整列表留着
  if (refresh.writeCache) {
    if (refresh.tracks.length > 0) writePlaylistDetailCache(cacheKey, { tracks: refresh.tracks })
    else removePlaylistDetailCache(cacheKey)
  }
  return { tracks: refresh.tracks, incomplete: refresh.incomplete }
}
