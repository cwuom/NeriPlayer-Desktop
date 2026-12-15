import { invoke } from '@tauri-apps/api/core'

/** 曲目所属的 YouTube Music 专辑；`browseId` 是 MPREb_ 专辑页，交给歌单详情页打开 */
export interface YouTubeTrackAlbum {
  browseId: string
  /** 署名行里的专辑名；只从菜单拿到专辑时为空 */
  title: string
}

export type YouTubeTrackAlbumFetcher = (videoId: string) => Promise<YouTubeTrackAlbum | null>

const YOUTUBE_ID_PREFIX = 'youtube:'
/** 正在播放页每换一首 YouTube Music 歌查一次；按最近使用保留，够覆盖一个长队列来回切 */
const MAX_CACHED = 200
const cache = new Map<string, Promise<YouTubeTrackAlbum | null>>()

/** `youtube:<videoId>` 曲目的视频 ID；其他来源返回 null */
export function youtubeVideoIdOf(trackId: string | null | undefined): string | null {
  if (!trackId?.startsWith(YOUTUBE_ID_PREFIX)) return null
  return trackId.slice(YOUTUBE_ID_PREFIX.length).trim() || null
}

export const fetchYouTubeTrackAlbum: YouTubeTrackAlbumFetcher = videoId =>
  invoke<YouTubeTrackAlbum | null>('get_youtube_track_album', { videoId })

/**
 * 查曲目所属专辑（#118）：同一首歌只请求一次，并发的查询共用同一个请求；
 * 请求失败不缓存，下次换回这首歌时再试
 */
export function lookupYouTubeTrackAlbum(
  videoId: string,
  fetcher: YouTubeTrackAlbumFetcher = fetchYouTubeTrackAlbum,
): Promise<YouTubeTrackAlbum | null> {
  const cached = cache.get(videoId)
  if (cached) {
    cache.delete(videoId)
    cache.set(videoId, cached)
    return cached
  }
  const pending = fetcher(videoId).then(
    album => (album?.browseId ? { browseId: album.browseId, title: album.title?.trim() ?? '' } : null),
    (error: unknown) => {
      if (cache.get(videoId) === pending) cache.delete(videoId)
      throw error
    },
  )
  cache.set(videoId, pending)
  while (cache.size > MAX_CACHED) {
    const oldest = cache.keys().next().value
    if (oldest === undefined) break
    cache.delete(oldest)
  }
  return pending
}

/** 测试用：清空查询缓存 */
export function clearYouTubeTrackAlbumCache() {
  cache.clear()
}
