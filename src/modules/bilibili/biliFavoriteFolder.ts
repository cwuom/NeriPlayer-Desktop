import { invoke } from '@tauri-apps/api/core'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { TrackInfo } from '@/types/track'
import { asRecord, dig, type JsonRecord } from '@/utils/json'

/** 收藏夹归属 id：接口给数字或字符串，其它形态视为缺失 */
export function biliOwnerId(value: unknown): string | number | undefined {
  return typeof value === 'number' || typeof value === 'string' ? value : undefined
}

interface RawFavoriteFolderLoad {
  info?: unknown
  signature?: unknown
  unchanged?: unknown
  tracks?: unknown
  missingPages?: unknown
  capped?: unknown
  hasCollections?: unknown
}

export interface BiliFavoriteFolderContents {
  /** 收藏夹头部：标题、封面、计数和归属 mid / fid */
  info: JsonRecord
  /** 第 1 页签名，随列表写进缓存，下次打开带回去比对 */
  signature: string
  /** 签名与缓存一致：后端没有再翻页，沿用缓存里的列表 */
  unchanged: boolean
  /** 收藏的合集已展开成其中的视频 */
  tracks: TrackInfo[]
  /** 请求失败或因风控没有请求的页数，大于 0 时列表不完整 */
  missingPages: number
  /** 翻到安全上限仍有下一页，只拿到了前面一部分 */
  capped: boolean
  /** 这次整夹加载展开过收藏的合集；签名一致没有翻页时为 false */
  hasCollections: boolean
}

/** 收藏夹与稍后再看的整夹加载共用；字段缺失或类型不对时按空列表、无缺页、未截断处理 */
export function parseBiliDetailPages(
  loaded: Pick<RawFavoriteFolderLoad, 'tracks' | 'missingPages' | 'capped'>,
): Pick<BiliFavoriteFolderContents, 'tracks' | 'missingPages' | 'capped'> {
  return {
    tracks: Array.isArray(loaded.tracks) ? loaded.tracks.map(normalizeTrack) : [],
    missingPages: Number(loaded.missingPages) || 0,
    capped: loaded.capped === true,
  }
}

let lastDetailLoadId = 0

/**
 * 详情页整夹加载的令牌：后端同一时间只跑最新一轮，旧的连同在途分页一起停下（对齐 Android cancelLoads）。
 * 取时间戳，页面刷新后也不会和后端还在跑的旧加载撞号
 */
export function nextBiliDetailLoadId(): number {
  lastDetailLoadId = Math.max(Date.now(), lastDetailLoadId + 1)
  return lastDetailLoadId
}

/** 离开详情页时停下这一轮；已被新一轮取代时后端什么也不做 */
export function cancelBiliDetailLoad(loadId: number) {
  void invoke('cancel_bili_detail_load', { loadId }).catch(() => {})
}

/** info 带齐标题和归属时才能直接当头部用 */
function favoriteFolderHeader(value: unknown): JsonRecord | null {
  const info = asRecord(value)
  if (!info || !String(info.title ?? '').trim()) return null
  const owner = biliOwnerId(info.mid ?? dig(info, 'upper', 'mid'))
  return owner !== undefined && biliOwnerId(info.fid) !== undefined ? info : null
}

/**
 * 收藏夹完整内容由后端一次取齐（3 页一组并发、碰到风控止损、展开收藏的合集），头部取第 1 页的 data.info；
 * info 缺归属时才回退 folder/info，免得自建 / 订阅判定退化。传入缓存的签名时，第 1 页没变就不再翻页。
 * loadId 来自 nextBiliDetailLoadId；isCurrent 变为 false 时放弃并返回 null
 */
export async function loadBiliFavoriteFolder(
  mediaId: number,
  loadId: number,
  isCurrent: () => boolean,
  cachedSignature?: string,
): Promise<BiliFavoriteFolderContents | null> {
  const loaded = await invoke<RawFavoriteFolderLoad>('get_bili_favorite_folder', {
    mediaId,
    cachedSignature: cachedSignature || null,
    loadId,
  })
  if (!isCurrent()) return null
  let info = favoriteFolderHeader(loaded.info)
  if (!info) {
    const fallback = await invoke<unknown>('get_bili_fav_folder_info', { mediaId })
    if (!isCurrent()) return null
    info = asRecord(dig(fallback, 'data')) ?? {}
  }
  return {
    info,
    signature: typeof loaded.signature === 'string' ? loaded.signature : '',
    unchanged: loaded.unchanged === true && !!cachedSignature,
    ...parseBiliDetailPages(loaded),
    hasCollections: loaded.hasCollections === true,
  }
}

/**
 * 收藏的合集里增删视频不会改第 1 页签名，展开过合集的快照只在这段时间内凭签名沿用；
 * 过期后不带签名整夹重拉一次，合集里的新视频才能出现、删掉的才会消失
 */
export const BILI_COLLECTION_SNAPSHOT_MAX_AGE_MS = 60 * 60_000

/** 随收藏夹列表一起缓存的快照信息 */
export interface BiliFolderSnapshot {
  /** 收藏夹第 1 页签名：下次打开时一致就不再翻页 */
  latestPageSignature?: string
  /** 上次整夹加载展开合集的时间；凭签名沿用缓存时保持不变，不随重写缓存续期 */
  collectionsExpandedAt?: number
}

/** 下次加载要带回后端比对的签名；展开过合集的快照过期（或时间不可信）时不带 */
export function reusableFolderSignature(snapshot: BiliFolderSnapshot | null | undefined, now = Date.now()): string | undefined {
  if (!snapshot?.latestPageSignature) return undefined
  const expandedAt = snapshot.collectionsExpandedAt
  if (expandedAt === undefined) return snapshot.latestPageSignature
  const age = now - expandedAt
  return age >= 0 && age < BILI_COLLECTION_SNAPSHOT_MAX_AGE_MS ? snapshot.latestPageSignature : undefined
}

/** 写缓存时的快照：沿用缓存时保留原来的展开时间，整夹重拉后按这次有没有合集重新记 */
export function nextFolderSnapshot(
  loaded: Pick<BiliFavoriteFolderContents, 'signature' | 'unchanged' | 'hasCollections'>,
  cached: BiliFolderSnapshot | null | undefined,
  now = Date.now(),
): BiliFolderSnapshot {
  const collectionsExpandedAt = loaded.unchanged
    ? cached?.collectionsExpandedAt
    : loaded.hasCollections ? now : undefined
  return { latestPageSignature: loaded.signature, collectionsExpandedAt }
}

export interface BiliFavoriteFolderRefresh {
  tracks: TrackInfo[]
  /** 有缺页：提示稍后重试 */
  incomplete: boolean
  /** 列表完整，可以同步收藏 */
  complete: boolean
  /**
   * 列表完整，连同签名写缓存；签名一致时也重写一遍，刷新写入时间，免得缓存到期后又整夹重拉。
   * 展开过合集的快照另按 collectionsExpandedAt 过期，重写不会给它续期
   */
  writeCache: boolean
}

/**
 * 决定这次显示哪份列表（对齐 Android resolveBiliFavoriteFolderRefresh）：签名一致沿用缓存；
 * 有缺页时不能当完整列表，有缓存就继续显示缓存，没有才显示这次拿到的部分
 */
export function resolveBiliFavoriteFolderRefresh(
  loaded: Pick<BiliFavoriteFolderContents, 'unchanged' | 'tracks' | 'missingPages' | 'capped'>,
  cachedTracks: TrackInfo[] | null,
): BiliFavoriteFolderRefresh {
  if (loaded.unchanged && cachedTracks) {
    return { tracks: cachedTracks, incomplete: false, complete: true, writeCache: true }
  }
  const incomplete = loaded.missingPages > 0
  const complete = !incomplete && !loaded.capped
  return {
    tracks: incomplete && cachedTracks ? cachedTracks : loaded.tracks,
    incomplete,
    complete,
    writeCache: complete,
  }
}
