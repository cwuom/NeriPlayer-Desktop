// 收藏平台歌单（对齐 Android FavoritePlaylistRepository）：存进本地收藏，随 GitHub / WebDAV 同步
import { invoke } from '@tauri-apps/api/core'
import { toBackendTrack } from '@/modules/lyrics/syncTrackPayload'
import type { TrackInfo } from '@/types/track'
import type { BiliPlaylistKind } from './biliPlaylistReference'
import { youtubePlaylistIdFromBrowseId } from './playlistUsage'

export type PlaylistFavoriteSource = 'netease' | 'neteaseAlbum' | 'bili' | 'youtubeMusic'

export interface PlaylistFavoriteTarget {
  source: PlaylistFavoriteSource
  /** 网易歌单 / 专辑、B 站收藏夹 / 合集的 id；YouTube Music 由后端按 playlistId 推导 */
  id?: string | number
  name: string
  coverUrl?: string
  trackCount: number
  browseId?: string
  playlistId?: string
  subtitle?: string
  /** 仅 B 站：合集 / 视频列表必须带上；收藏夹不带时由后端按归属判断自建或订阅 */
  biliKind?: BiliPlaylistKind
  fid?: string | number
  mid?: string | number
}

function payload(target: PlaylistFavoriteTarget) {
  const text = (value: string | number | undefined) => (value === undefined || value === '' ? undefined : String(value))
  return {
    ...target,
    id: text(target.id),
    fid: text(target.fid),
    mid: text(target.mid),
    coverUrl: target.coverUrl ?? '',
    trackCount: Math.max(0, Math.round(target.trackCount || 0)),
  }
}

/** 同一个歌单在两种收藏状态之间切换前后应当得到同一个键，用于丢弃过期的查询结果 */
export function playlistFavoriteKey(target: PlaylistFavoriteTarget): string {
  return [target.source, target.id ?? '', target.browseId ?? '', target.playlistId ?? '', target.biliKind ?? '', target.mid ?? ''].join('|')
}

export function isPlaylistFavorite(target: PlaylistFavoriteTarget): Promise<boolean> {
  return invoke<boolean>('is_playlist_favorite', { playlist: payload(target) })
}

export function setPlaylistFavorite(target: PlaylistFavoriteTarget, tracks: TrackInfo[], favorite: boolean): Promise<boolean> {
  return invoke<boolean>('set_playlist_favorite', {
    playlist: payload(target),
    tracks: favorite ? tracks.map(toBackendTrack) : [],
    favorite,
  })
}

/** 已收藏的歌单加载完后同步最新元数据与曲目；未收藏时后端不做任何事 */
export function refreshPlaylistFavorite(target: PlaylistFavoriteTarget, tracks: TrackInfo[]): Promise<boolean> {
  return invoke<boolean>('refresh_playlist_favorite', { playlist: payload(target), tracks: tracks.map(toBackendTrack) })
}

/** 首页、音乐库卡片上的远端歌单摘要 */
export interface PlatformPlaylistSummary {
  id: string | number
  name: string
  coverUrl?: string
  trackCount?: number
  /** 仅 B 站 */
  kind?: BiliPlaylistKind
  mid?: string
  fid?: string
  uploader?: string
}

/// 卡片右键菜单里收藏用的目标（对齐 Android 首页长按、音乐库列表菜单的收藏，曲目快照留到打开详情页时补）；
/// 只有远端歌单能收藏，其它平台、YouTube 专辑、缺 UP 主 mid 的合集一律返回 null
export function platformPlaylistFavoriteTarget(
  platform: string | undefined,
  playlist: PlatformPlaylistSummary,
  options: { album?: boolean } = {},
): PlaylistFavoriteTarget | null {
  const id = String(playlist.id ?? '').trim()
  const name = playlist.name.trim()
  if (!id || !name) return null
  const base = { name, coverUrl: playlist.coverUrl || undefined, trackCount: playlist.trackCount || 0 }
  switch (platform) {
    case 'netease':
      return /^[1-9]\d*$/.test(id) ? { ...base, source: options.album ? 'neteaseAlbum' : 'netease', id } : null
    case 'bilibili': {
      if (!/^[1-9]\d*$/.test(id)) return null
      const archive = playlist.kind === 'COLLECTION' || playlist.kind === 'SERIES'
      if (archive && !/^[1-9]\d*$/.test(playlist.mid ?? '')) return null
      return {
        ...base, source: 'bili', id, biliKind: playlist.kind, mid: playlist.mid, fid: playlist.fid, subtitle: playlist.uploader || undefined,
      }
    }
    case 'youtube':
      // MPRE 开头的是专辑，不是歌单
      if (/^MPRE/i.test(id)) return null
      return { ...base, source: 'youtubeMusic', browseId: id, playlistId: youtubePlaylistIdFromBrowseId(id) }
    default:
      return null
  }
}
