import type { TrackInfo } from '@/types/track'
import { accountCacheScope, playlistDetailCacheKey } from '@/modules/library/playlistDetailCache'
import type { YouTubeContentLabel } from './youtubeContent'

/**
 * 歌单详情的加载顺序（对齐 Android YouTubeMusicPlaylistDetailViewModel.loadPlaylist）：
 * 6 小时内的缓存直接用；过期时先拉首屏，首屏已是全部就落定，首屏签名与缓存一致就沿用缓存，
 * 否则先展示首屏再翻完全部。大歌单不用等几十个串行请求才出列表，也不会每次打开都重拉
 */
export const YOUTUBE_PLAYLIST_CACHE_FRESHNESS_MS = 6 * 60 * 60 * 1000
const SIGNATURE_TRACK_LIMIT = 100

export interface YouTubePlaylistSnapshot {
  playlistName: string
  subtitle: string
  coverUrl: string
  /** 全量曲目；露骨 / MV 只在展示时按偏好隐藏 */
  tracks: TrackInfo[]
  contentLabels: Record<string, YouTubeContentLabel>
}

export interface YouTubePlaylistCacheValue extends YouTubePlaylistSnapshot {
  savedAt?: number
  firstPageSignature?: string
}

export interface YouTubePlaylistRemoteDetail extends YouTubePlaylistSnapshot {
  /** 没翻到最后一页（首屏预览或续页中断） */
  incomplete: boolean
  /** 完整响应确认歌单已被清空；残缺的空结果不算，不能用它顶掉缓存 */
  confirmedEmpty?: boolean
}

export type YouTubePlaylistLoadOutcome =
  /** 6 小时内的缓存，没有发请求 */
  | 'fresh-cache'
  /** 首屏已是全部曲目（含确认清空的歌单） */
  | 'preview-complete'
  /** 首屏签名与缓存一致，沿用缓存 */
  | 'cache-confirmed'
  /** 翻完了全部分页 */
  | 'full'
  /** 网络失败或结果不如缓存完整，沿用缓存 */
  | 'cache-fallback'
  /** 全量失败，保留已经展示的首屏 */
  | 'preview-only'
  | 'failed'

export interface YouTubePlaylistLoader {
  readCache(): Promise<YouTubePlaylistCacheValue | null>
  /** maxPages 为 1 时只取首屏 */
  fetchDetail(maxPages?: number): Promise<YouTubePlaylistRemoteDetail>
  showCache(cache: YouTubePlaylistCacheValue): void
  /** loading 为 true 表示这是首屏预览，全量还在路上 */
  showRemote(detail: YouTubePlaylistRemoteDetail, loading: boolean): void
}

export interface YouTubePlaylistLoadResult {
  outcome: YouTubePlaylistLoadOutcome
  error?: unknown
}

/** playlistId 加前 100 首的曲目 id：首屏没变就认为歌单没变 */
export function youtubePlaylistSignature(playlistId: string, tracks: readonly TrackInfo[]): string {
  return `${playlistId}#${tracks.slice(0, SIGNATURE_TRACK_LIMIT).map(track => `${track.id}|`).join('')}`
}

export function isYouTubePlaylistCacheFresh(cache: YouTubePlaylistCacheValue, now: number): boolean {
  const savedAt = cache.savedAt ?? 0
  const age = now - savedAt
  return cache.tracks.length > 0 && savedAt > 0 && age >= 0 && age < YOUTUBE_PLAYLIST_CACHE_FRESHNESS_MS
}

export function youtubePlaylistCacheValue(detail: YouTubePlaylistSnapshot, playlistId: string, now: number): YouTubePlaylistCacheValue {
  return {
    playlistName: detail.playlistName,
    subtitle: detail.subtitle,
    coverUrl: detail.coverUrl,
    tracks: detail.tracks,
    contentLabels: detail.contentLabels,
    savedAt: now,
    firstPageSignature: youtubePlaylistSignature(playlistId, detail.tracks),
  }
}

export interface YouTubePlaylistCacheAccount {
  loggedIn: boolean
  nickname: string | null
  avatarUrl: string | null
}

/**
 * 登录后的歌单详情因账号而异（喜欢的音乐 VLLM、私人歌单、个性化合辑），缓存按账号区分，
 * 否则 6 小时内换号再打开会直接用上一个账号的曲目。资料还没补全时认不出是谁，返回 null 不用缓存
 */
export function youtubePlaylistCacheKey(browseId: string, catalogKey: string | null, account: YouTubePlaylistCacheAccount): string | null {
  if (!catalogKey || (account.loggedIn && (!account.nickname || !account.avatarUrl))) return null
  const identity = account.loggedIn ? `${account.nickname}\n${account.avatarUrl}` : null
  return playlistDetailCacheKey('youtube-playlist-v5', `${browseId}@${catalogKey}@${accountCacheScope(identity)}`)
}

/** 首屏阶段要么已经有了结论，要么记下首屏是否已经展示，接着翻全量 */
type YouTubePlaylistPreviewStep = { result: YouTubePlaylistLoadResult } | { previewShown: boolean }

async function previewAgainstCache(
  loader: YouTubePlaylistLoader, cached: YouTubePlaylistCacheValue, playlistId: string, now: number,
): Promise<YouTubePlaylistPreviewStep> {
  loader.showCache(cached)
  if (isYouTubePlaylistCacheFresh(cached, now)) return { result: { outcome: 'fresh-cache' } }
  let preview: YouTubePlaylistRemoteDetail
  try {
    preview = await loader.fetchDetail(1)
  } catch (error) {
    return { result: { outcome: 'cache-fallback', error } }
  }
  if (!preview.incomplete && (preview.tracks.length > 0 || preview.confirmedEmpty)) {
    loader.showRemote(preview, false)
    return { result: { outcome: 'preview-complete' } }
  }
  if (preview.tracks.length === 0 || youtubePlaylistSignature(playlistId, preview.tracks) === cached.firstPageSignature) {
    return { result: { outcome: 'cache-confirmed' } }
  }
  loader.showRemote(preview, true)
  return { previewShown: true }
}

async function previewWithoutCache(loader: YouTubePlaylistLoader): Promise<YouTubePlaylistPreviewStep> {
  // 首屏拿不到不算失败，接着按全量再试一次
  const preview = await loader.fetchDetail(1).catch(() => null)
  if (!preview || (preview.tracks.length === 0 && !preview.confirmedEmpty)) return { previewShown: false }
  loader.showRemote(preview, preview.incomplete)
  return preview.incomplete ? { previewShown: true } : { result: { outcome: 'preview-complete' } }
}

/** 续页中断时，已有的缓存曲目更多就继续沿用，不让一次分页失败把列表截短 */
function cacheOutlastsFull(cached: YouTubePlaylistCacheValue, full: YouTubePlaylistRemoteDetail): boolean {
  if (full.tracks.length === 0) return !full.confirmedEmpty
  return full.incomplete && cached.tracks.length > full.tracks.length
}

function fullLoadFailed(
  loader: YouTubePlaylistLoader, cached: YouTubePlaylistCacheValue | null, previewShown: boolean, error: unknown,
): YouTubePlaylistLoadResult {
  if (cached) {
    loader.showCache(cached)
    return { outcome: 'cache-fallback', error }
  }
  return { outcome: previewShown ? 'preview-only' : 'failed', error }
}

async function loadFullPlaylist(
  loader: YouTubePlaylistLoader, cached: YouTubePlaylistCacheValue | null, previewShown: boolean,
): Promise<YouTubePlaylistLoadResult> {
  let full: YouTubePlaylistRemoteDetail
  try {
    full = await loader.fetchDetail()
  } catch (error) {
    return fullLoadFailed(loader, cached, previewShown, error)
  }
  if (cached && cacheOutlastsFull(cached, full)) {
    loader.showCache(cached)
    return { outcome: 'cache-fallback' }
  }
  if (previewShown && full.tracks.length === 0 && !full.confirmedEmpty) return { outcome: 'preview-only' }
  loader.showRemote(full, false)
  return { outcome: 'full' }
}

export async function loadYouTubePlaylist(
  loader: YouTubePlaylistLoader,
  options: { playlistId: string; forceRefresh?: boolean; now?: number },
): Promise<YouTubePlaylistLoadResult> {
  const now = options.now ?? Date.now()
  const cached = options.forceRefresh ? null : await loader.readCache().catch(() => null)
  const step = cached
    ? await previewAgainstCache(loader, cached, options.playlistId, now)
    : await previewWithoutCache(loader)
  if ('result' in step) return step.result
  return loadFullPlaylist(loader, cached, step.previewShown)
}
