import type { TrackInfo } from '@/types/track'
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
}

export type YouTubePlaylistLoadOutcome =
  /** 6 小时内的缓存，没有发请求 */
  | 'fresh-cache'
  /** 首屏已是全部曲目 */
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

export async function loadYouTubePlaylist(
  loader: YouTubePlaylistLoader,
  options: { playlistId: string; forceRefresh?: boolean; now?: number },
): Promise<YouTubePlaylistLoadResult> {
  const now = options.now ?? Date.now()
  const cached = options.forceRefresh ? null : await loader.readCache().catch(() => null)
  let previewShown = false
  if (cached) {
    loader.showCache(cached)
    if (isYouTubePlaylistCacheFresh(cached, now)) return { outcome: 'fresh-cache' }
    let preview: YouTubePlaylistRemoteDetail
    try {
      preview = await loader.fetchDetail(1)
    } catch (error) {
      return { outcome: 'cache-fallback', error }
    }
    if (!preview.incomplete && preview.tracks.length > 0) {
      loader.showRemote(preview, false)
      return { outcome: 'preview-complete' }
    }
    if (preview.tracks.length === 0
      || youtubePlaylistSignature(options.playlistId, preview.tracks) === cached.firstPageSignature) {
      return { outcome: 'cache-confirmed' }
    }
    loader.showRemote(preview, true)
    previewShown = true
  } else {
    // 首屏拿不到不算失败，接着按全量再试一次
    const preview = await loader.fetchDetail(1).catch(() => null)
    if (preview && preview.tracks.length > 0) {
      loader.showRemote(preview, preview.incomplete)
      if (!preview.incomplete) return { outcome: 'preview-complete' }
      previewShown = true
    }
  }

  let full: YouTubePlaylistRemoteDetail
  try {
    full = await loader.fetchDetail()
  } catch (error) {
    if (cached) {
      loader.showCache(cached)
      return { outcome: 'cache-fallback', error }
    }
    return { outcome: previewShown ? 'preview-only' : 'failed', error }
  }
  // 续页中断时，已有的缓存曲目更多就继续沿用，不让一次分页失败把列表截短
  if (cached && (full.tracks.length === 0 || (full.incomplete && cached.tracks.length > full.tracks.length))) {
    loader.showCache(cached)
    return { outcome: 'cache-fallback' }
  }
  if (previewShown && full.tracks.length === 0) return { outcome: 'preview-only' }
  loader.showRemote(full, false)
  return { outcome: 'full' }
}
