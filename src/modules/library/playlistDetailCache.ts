import type { TrackInfo } from '@/types/track'
import { getCachedValue, removeCachedValue, setCachedValue } from '@/modules/persistence/persistentCache'

const PLAYLIST_DETAIL_CACHE_MAX_AGE_MS = 7 * 24 * 60 * 60 * 1000
const PLAYLIST_DETAIL_CACHE_MAX_ENTRIES = 200
const PLAYLIST_DETAIL_CACHE_MAX_BYTES = 128 * 1024 * 1024

export interface PlaylistDetailCacheValue {
  playlistName?: string
  folderName?: string
  coverUrl?: string
  trackCount?: number
  playCount?: number
  mediaCount?: number
  description?: string
  creator?: string
  subtitle?: string
  tracks: TrackInfo[]
}

function normalizeTrack(track: TrackInfo): TrackInfo {
  return {
    id: String(track.id || ''),
    title: String(track.title || ''),
    artist: String(track.artist || ''),
    album: String(track.album || ''),
    durationMs: Number(track.durationMs || 0),
    coverUrl: String(track.coverUrl || ''),
    audioUrl: String(track.audioUrl || ''),
    source: track.source,
    addedAt: Number(track.addedAt || 0),
    syncPayload: track.syncPayload,
    playlistKey: track.playlistKey,
  }
}

function normalizeDetail(value: PlaylistDetailCacheValue): PlaylistDetailCacheValue {
  return {
    ...value,
    tracks: Array.isArray(value.tracks) ? value.tracks.map(normalizeTrack) : [],
  }
}

export async function getCachedPlaylistDetail(key: string): Promise<PlaylistDetailCacheValue | null> {
  const cached = await getCachedValue<PlaylistDetailCacheValue>(
    'platform_detail',
    key,
    PLAYLIST_DETAIL_CACHE_MAX_AGE_MS,
  )
  if (!cached) return null

  const detail = normalizeDetail(cached)
  return detail.tracks.length > 0 ? detail : null
}

export async function saveCachedPlaylistDetail(key: string, value: PlaylistDetailCacheValue) {
  const detail = normalizeDetail(value)
  if (detail.tracks.length === 0) return

  await setCachedValue('platform_detail', key, detail, {
    maxAgeMs: PLAYLIST_DETAIL_CACHE_MAX_AGE_MS,
    maxEntries: PLAYLIST_DETAIL_CACHE_MAX_ENTRIES,
    maxBytes: PLAYLIST_DETAIL_CACHE_MAX_BYTES,
  })
}

// 网易云私人雷达和雷达歌单因人而异：按账号区分缓存（对齐 Android NeteaseRadarCacheContext），
// 切换账号后不会先看到上一个账号的雷达
const NETEASE_RADAR_PLAYLIST_IDS = new Set(['3136952023', '5320167908', '5362359247', '5300458264', '5327906368', '5341776086'])

function shortHash(value: string): string {
  let hash = 0x811c9dc5
  for (let index = 0; index < value.length; index++) {
    hash ^= value.charCodeAt(index)
    hash = Math.imul(hash, 0x01000193)
  }
  return (hash >>> 0).toString(16).padStart(8, '0')
}

/** 缓存键里的账号段：只放账号标识的短哈希，不把昵称等原文写进缓存键 */
export function accountCacheScope(account?: string | null): string {
  return account ? `account-${shortHash(account)}` : 'public'
}

export function playlistDetailCacheKey(kind: string, id: string | number): string {
  return `${kind}:${id}`
}

/**
 * 网易云歌单详情的缓存键。雷达歌单按账号 ID 区分：昵称可能重名，不能用来认账号。
 * 分不清是哪个账号时返回 null，这次既不读也不写缓存：已登录却还没取到账号 ID，或者登录状态还没确认，
 * 后者界面上显示未登录，请求用的却可能是已登录的会话。
 * uid、guest 两段是新起的：旧版按昵称区分，没有昵称时也存进 public，那些缓存分不清归谁，不能再读
 */
export function neteasePlaylistCacheKey(
  id: string | number,
  account: { loggedIn: boolean; accountId: string | null },
  statusConfirmed: boolean,
): string | null {
  const key = playlistDetailCacheKey('netease-playlist', id)
  if (!NETEASE_RADAR_PLAYLIST_IDS.has(String(id))) return key
  if (!account.loggedIn) return statusConfirmed ? `${key}:guest` : null
  return account.accountId ? `${key}:uid-${shortHash(account.accountId)}` : null
}

export async function readPlaylistDetailCache<T extends PlaylistDetailCacheValue>(key: string): Promise<T | null> {
  return await getCachedPlaylistDetail(key) as T | null
}

export function writePlaylistDetailCache<T extends PlaylistDetailCacheValue>(key: string, value: T) {
  void saveCachedPlaylistDetail(key, value)
}

/**
 * 用完整列表替换缓存：空列表不会写进缓存，列表确实清空时要删掉旧缓存，
 * 否则下次打开或请求失败时仍显示已不存在的曲目
 */
export async function replacePlaylistDetailCache<T extends PlaylistDetailCacheValue>(key: string, value: T) {
  if (value.tracks.length > 0) await saveCachedPlaylistDetail(key, value)
  else await removeCachedValue('platform_detail', key)
}

/**
 * 网络结果没加载完整时，已展示的缓存若曲目更多就继续沿用，
 * 避免一次分页中断把列表和缓存一起截短
 */
export async function shouldKeepCachedDetail(
  preview: CachedDetailPreview,
  incomplete: boolean,
  cachedCount: () => number,
  freshCount: number,
): Promise<boolean> {
  if (!incomplete) return false
  return (await preview.shown()) && cachedCount() > freshCount
}

export interface CachedDetailPreview {
  /** 网络数据就绪时调用，之后读到的缓存不再覆盖新数据 */
  markFresh(): void
  /** 缓存是否已用于展示（等待读取完成） */
  shown(): Promise<boolean>
}

/**
 * 首屏缓存与网络刷新并行：调用方先发出网络请求，缓存读到后只在新数据
 * 到达之前用于展示，请求顺序与没有缓存时一致
 */
export function previewCachedDetail<T extends PlaylistDetailCacheValue>(
  key: string,
  show: (cached: T) => boolean | void,
): CachedDetailPreview {
  let fresh = false
  const read = readPlaylistDetailCache<T>(key)
    .then(cached => !!cached && !fresh && show(cached) !== false)
    .catch(() => false)
  return {
    markFresh() { fresh = true },
    shown: () => read,
  }
}
