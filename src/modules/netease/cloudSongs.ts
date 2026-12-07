// 网易云云盘：单页数据由后端解析，这里负责顺序翻页（对齐 Android NeteaseCloudViewModel.loadAllPages）
import { invoke } from '@tauri-apps/api/core'
import type { TrackInfo } from '@/types/track'
import { resolveNeteaseCover } from '@/utils/neteaseCover'

/** 与 neri-platform api/netease/cloud.rs 的 CLOUD_LOGIN_REQUIRED 一致 */
export const NETEASE_CLOUD_LOGIN_REQUIRED = 'NETEASE_CLOUD_LOGIN_REQUIRED'

export interface NeteaseCloudSong {
  id: number
  name: string
  artist: string
  album: string
  albumId: number
  durationMs: number
  coverUrl: string | null
}

export interface NeteaseCloudPage {
  songs: NeteaseCloudSong[]
  consumed: number
  totalCount: number
  usedBytes: number
  maxBytes: number
  hasMore: boolean
  fingerprint: string
}

export interface NeteaseCloudSnapshot {
  tracks: TrackInfo[]
  totalCount: number
  usedBytes: number
  maxBytes: number
  /** 列表可能只是前缀（还在翻页、服务端重复同一页或中途失败），此时不能整列入队 */
  incomplete: boolean
  loadingMore: boolean
}

export function fetchNeteaseCloudPage(offset: number): Promise<NeteaseCloudPage> {
  return invoke<NeteaseCloudPage>('get_netease_cloud_page', { offset })
}

export function isNeteaseCloudLoginRequired(error: unknown): boolean {
  return String(error ?? '').includes(NETEASE_CLOUD_LOGIN_REQUIRED)
}

export function neteaseCloudSongToTrack(song: NeteaseCloudSong): TrackInfo {
  return {
    id: `netease:${song.id}`,
    title: song.name,
    artist: song.artist,
    album: song.album,
    durationMs: song.durationMs,
    coverUrl: resolveNeteaseCover(song.coverUrl),
    audioUrl: '',
  }
}

/** 只有完整加载的列表才能整列播放或入队，否则队列会被截成前缀 */
export function canQueueNeteaseCloudTracks(hasTracks: boolean, incomplete: boolean): boolean {
  return hasTracks && !incomplete
}

/** 云盘按上传时间倒序返回，封面取最新一首带封面的歌 */
export function neteaseCloudCoverUrl(tracks: readonly TrackInfo[]): string {
  return tracks.find(track => track.coverUrl.trim())?.coverUrl ?? ''
}

/** 下一页的 offset；返回 null 表示停止翻页 */
export function nextNeteaseCloudOffset(page: NeteaseCloudPage, offset: number): number | null {
  if (!page.hasMore || page.consumed <= 0) return null
  const next = offset + page.consumed
  // count 只是停止循环的上限，hasMore 仍为 true 时列表可能不完整
  return page.totalCount > 0 && next >= page.totalCount ? null : next
}

function appendNewTracks(loaded: TrackInfo[], seen: Set<number>, songs: readonly NeteaseCloudSong[]) {
  for (const song of songs) {
    if (seen.has(song.id)) continue
    seen.add(song.id)
    loaded.push(neteaseCloudSongToTrack(song))
  }
}

/**
 * 顺序拉完所有分页，每页都交给 onPage 先上屏。返回最终快照；isCurrent 变为 false 时返回 null。
 * 服务端忽略 offset 时会原样重复同一页，按原始响应摘要识别，不能按「没有新增歌曲」判断。
 * 只有服务端明确没有下一页才算完整，空页、重复页和 count 截止都只是停止循环，列表仍可能是前缀
 */
export async function loadNeteaseCloudPages(
  fetchPage: (offset: number) => Promise<NeteaseCloudPage>,
  onPage: (snapshot: NeteaseCloudSnapshot) => void,
  isCurrent: () => boolean,
): Promise<NeteaseCloudSnapshot | null> {
  const loaded: TrackInfo[] = []
  const seen = new Set<number>()
  let snapshot: NeteaseCloudSnapshot | null = null
  let previousFingerprint: string | null = null
  let offset: number | null = 0
  while (offset !== null) {
    const page = await fetchPage(offset)
    if (!isCurrent()) return null
    if (page.fingerprint === previousFingerprint) break
    previousFingerprint = page.fingerprint
    appendNewTracks(loaded, seen, page.songs)
    snapshot = {
      tracks: [...loaded],
      totalCount: Math.max(page.totalCount, loaded.length),
      usedBytes: page.usedBytes,
      maxBytes: page.maxBytes,
      incomplete: page.hasMore,
      loadingMore: page.hasMore,
    }
    onPage(snapshot)
    offset = nextNeteaseCloudOffset(page, offset)
  }
  return snapshot && { ...snapshot, loadingMore: false }
}
