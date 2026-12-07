import { asArray, dig } from '@/utils/json'
import type { BiliPlaylistKind } from './biliPlaylistReference'

// 收藏夹接口里合集条目的资源类型（Android BILI_RESOURCE_TYPE_COLLECTION）
const BILI_RESOURCE_TYPE_COLLECTION = 21

export interface BiliLibraryPlaylist {
  id: string | number
  name: string
  coverUrl: string
  trackCount: number
  kind: BiliPlaylistKind
  /** 收藏夹或合集所属 UP 主 mid，合集详情要靠它分页拉取 */
  mid?: string
  /** 收藏夹原始 fid，收藏时写进 Android 同款 browseId */
  fid?: string
  /** UP 主名；自己创建的收藏夹不带 */
  uploader?: string
}

export type BiliLibraryCategory = 'favorites' | 'collections'

function platformId(value: unknown): string | number {
  return typeof value === 'number' ? value : String(value ?? '')
}

function positiveId(value: unknown): string {
  const text = String(value ?? '')
  return /^[1-9]\d*$/.test(text) ? text : ''
}

function https(url: string): string {
  return url.startsWith('http://') ? `https://${url.slice(7)}` : url.startsWith('//') ? `https:${url}` : url
}

function folderKind(raw: unknown, fallbackKind: BiliPlaylistKind): BiliPlaylistKind {
  return Number(dig(raw, 'type')) === BILI_RESOURCE_TYPE_COLLECTION ? 'COLLECTION' : fallbackKind
}

function folderTrackCount(raw: unknown): number {
  return Number(dig(raw, 'media_count') ?? dig(raw, 'total')) || 0
}

/** 收藏夹的 mid / fid / UP 主名；自建收藏夹不带 UP 主名 */
function folderOwner(raw: unknown, kind: BiliPlaylistKind, currentMid: string): Pick<BiliLibraryPlaylist, 'mid' | 'fid' | 'uploader'> {
  const mid = positiveId(dig(raw, 'mid')) || positiveId(dig(raw, 'upper', 'mid'))
  const fid = positiveId(dig(raw, 'fid'))
  const upperName = String(dig(raw, 'upper', 'name') ?? '').trim()
  const fallbackName = mid !== currentMid ? mid : ''
  const uploader = kind === 'CREATED_FAVORITE' ? '' : upperName || fallbackName
  return {
    ...(mid ? { mid } : {}),
    ...(fid ? { fid } : {}),
    ...(uploader ? { uploader } : {}),
  }
}

function mapFolder(raw: unknown, fallbackKind: BiliPlaylistKind, currentMid: string): BiliLibraryPlaylist | null {
  // 对齐 Android mapBiliFolders：state 非 0 是已失效的收藏夹
  if (Number(dig(raw, 'state') ?? 0) !== 0) return null
  const id = platformId(dig(raw, 'id'))
  const name = String(dig(raw, 'title') ?? dig(raw, 'name') ?? '').trim()
  if (!positiveId(id) || !name) return null
  const kind = folderKind(raw, fallbackKind)
  return {
    id,
    name,
    coverUrl: https(String(dig(raw, 'cover') ?? '')),
    trackCount: folderTrackCount(raw),
    kind,
    ...folderOwner(raw, kind, currentMid),
  }
}

/// 解析 get_user_playlists('bilibili')：data.list 是自建收藏夹，data.collected 是订阅的收藏夹与合集
export function parseBiliLibraryPlaylists(data: unknown, currentMid = ''): BiliLibraryPlaylist[] {
  const created = asArray(dig(data, 'data', 'list')).map(raw => mapFolder(raw, 'CREATED_FAVORITE', currentMid))
  const collected = asArray(dig(data, 'data', 'collected')).map(raw => mapFolder(raw, 'COLLECTED_FAVORITE', currentMid))
  const seen = new Set<string>()
  return [...created, ...collected].filter((item): item is BiliLibraryPlaylist => {
    if (!item) return false
    const key = `${item.kind}:${item.id}`
    if (seen.has(key)) return false
    seen.add(key)
    return true
  })
}

/** 缓存里旧版本写入的条目没有 kind，一律按自建收藏夹处理 */
export function biliPlaylistKindOf(item: { kind?: string }): BiliPlaylistKind {
  return item.kind === 'COLLECTED_FAVORITE' || item.kind === 'COLLECTION' || item.kind === 'SERIES'
    ? item.kind
    : 'CREATED_FAVORITE'
}

export function biliLibraryCategoryOf(item: { kind?: string }): BiliLibraryCategory {
  const kind = biliPlaylistKindOf(item)
  return kind === 'COLLECTION' || kind === 'SERIES' ? 'collections' : 'favorites'
}
