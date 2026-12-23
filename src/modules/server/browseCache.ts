// 服务器曲库的浏览快照（对齐 Android SubsonicBrowseCache / SubsonicCatalog）
//
// 目录一次拉全，之后的搜索和切换分类都在本机完成；先显示上次的快照，再按新鲜度决定要不要问服务器。
// 键里带配置版本，重新登录后不会读到旧账号看到的内容
import { getCachedValue, setCachedValue } from '@/modules/persistence/persistentCache'
import { browseServer } from './api'
import type { ServerBrowseRequest, ServerPage, ServerProfile } from './types'

export const SERVER_CATEGORIES = ['albums', 'songs', 'artists', 'playlists', 'favorites'] as const
export type ServerCategory = typeof SERVER_CATEGORIES[number]

const MINUTE_MS = 60_000
const DAY_MS = 24 * 60 * MINUTE_MS
/** 协议规定的单页上限 */
const CATALOG_PAGE_SIZE = 500
const MEMORY_MAX_PAGES = 64
const MEMORY_MAX_ITEMS = 20_000
const STORED = { maxAgeMs: 30 * DAY_MS, maxEntries: 400, maxBytes: 128 * 1024 * 1024 }

interface Snapshot {
  page: ServerPage
  savedAtMs: number
}

interface PageSource {
  key: string
  freshMs: number
  /** 搜索结果和随机歌曲不写磁盘 */
  stored: boolean
  fetch: (onProgress: (page: ServerPage) => void) => Promise<ServerPage>
}

interface PendingLoad {
  promise: Promise<ServerPage>
  listeners: Set<(page: ServerPage) => void>
}

export interface LoadOptions {
  /** 不看新鲜度，直接问服务器 */
  force?: boolean
  /** 大曲库分很多页，先把已经拿到的显示出来 */
  onProgress?: (page: ServerPage) => void
}

const memory = new Map<string, Snapshot>()
const pending = new Map<string, PendingLoad>()
/** 当前有效的配置版本；账号移除或改密后，晚到的结果不能再写回缓存 */
let revisions = new Map<string, number>()
/** 每清理一次加一，清理之前开始的读取据此不再写回 */
let generation = 0

export function emptyServerPage(): ServerPage {
  return { albums: [], artists: [], songs: [], hasMore: false }
}

export function serverPageSize(page: ServerPage): number {
  return page.albums.length + page.artists.length + page.songs.length
}

function cacheKey(profile: ServerProfile, name: string): string {
  return `${profile.id}:${profile.revision}:${name}`
}

function isCurrent(profile: ServerProfile): boolean {
  return revisions.get(profile.id) === profile.revision
}

/** 账号列表变化时调用：不再使用的账号和旧版本的快照立即丢弃 */
export function retainServerSnapshots(profiles: readonly ServerProfile[]) {
  revisions = new Map(profiles.map(profile => [profile.id, profile.revision]))
  for (const key of [...memory.keys()]) {
    const [id, revision] = key.split(':')
    if (revisions.get(id) !== Number(revision)) memory.delete(key)
  }
}

/** 用户清理了缓存：正在进行的读取照常给出结果，但不再写回 */
export function clearServerSnapshots() {
  generation++
  memory.clear()
  pending.clear()
}

function remember(key: string, snapshot: Snapshot) {
  memory.delete(key)
  memory.set(key, snapshot)
  let items = 0
  for (const entry of memory.values()) items += serverPageSize(entry.page)
  // 刚放进去的这份总是留着，哪怕它自己就超过上限
  for (const [oldest, entry] of memory) {
    if (oldest === key || (memory.size <= MEMORY_MAX_PAGES && items <= MEMORY_MAX_ITEMS)) break
    memory.delete(oldest)
    items -= serverPageSize(entry.page)
  }
}

async function snapshotOf(profile: ServerProfile, source: PageSource): Promise<Snapshot | null> {
  const key = cacheKey(profile, source.key)
  const cached = memory.get(key)
  if (cached) {
    remember(key, cached)
    return cached
  }
  if (!source.stored) return null
  const startedIn = generation
  const stored = await getCachedValue<Snapshot>('server_browse', key, STORED.maxAgeMs)
  if (!stored?.page || !isCurrent(profile) || startedIn !== generation) return null
  if (!memory.has(key)) remember(key, stored)
  return stored
}

function start(profile: ServerProfile, source: PageSource): PendingLoad {
  const key = cacheKey(profile, source.key)
  const listeners = new Set<(page: ServerPage) => void>()
  const startedIn = generation
  const promise = source.fetch(page => listeners.forEach(listener => listener(page)))
    .then((page) => {
      if (isCurrent(profile) && startedIn === generation) {
        const snapshot = { page, savedAtMs: Date.now() }
        remember(key, snapshot)
        if (source.stored) void setCachedValue('server_browse', key, snapshot, STORED)
      }
      return page
    })
    .finally(() => {
      if (pending.get(key)?.promise === promise) pending.delete(key)
    })
  const load = { promise, listeners }
  pending.set(key, load)
  return load
}

async function freshPage(profile: ServerProfile, source: PageSource): Promise<ServerPage | null> {
  const cached = await snapshotOf(profile, source)
  if (!cached) return null
  // 时钟往回拨过时 age 为负，当作过期
  const age = Date.now() - cached.savedAtMs
  return age >= 0 && age < source.freshMs ? cached.page : null
}

async function loadPage(profile: ServerProfile, source: PageSource, options: LoadOptions = {}): Promise<ServerPage> {
  const fresh = options.force ? null : await freshPage(profile, source)
  if (fresh) return fresh
  const load = pending.get(cacheKey(profile, source.key)) ?? start(profile, source)
  const { onProgress } = options
  if (onProgress) load.listeners.add(onProgress)
  try {
    return await load.promise
  } finally {
    if (onProgress) load.listeners.delete(onProgress)
  }
}

/** 有些服务器忽略偏移，每次都返回同一页；不当场停下会一直请求下去 */
async function completeCatalog(
  profile: ServerProfile,
  request: (offset: number) => ServerBrowseRequest,
  onProgress: (page: ServerPage) => void,
): Promise<ServerPage> {
  const all = emptyServerPage()
  const seen = new Set<string>()
  const artistArtwork: Record<string, string> = {}
  const addNew = <T extends { id: string }>(target: T[], rows: T[]) => {
    for (const row of rows) {
      if (seen.has(row.id)) continue
      seen.add(row.id)
      target.push(row)
    }
  }
  for (let offset = 0; ;) {
    const page = await browseServer(profile.id, request(offset))
    const known = seen.size
    addNew(all.albums, page.albums)
    addNew(all.songs, page.songs)
    Object.assign(artistArtwork, page.artistArtwork)
    const received = serverPageSize(page)
    if (page.hasMore && seen.size === known) throw new Error('subsonic:response')
    if (!page.hasMore || received === 0) break
    offset += received
    onProgress({ ...all, albums: [...all.albums], songs: [...all.songs] })
  }
  return Object.keys(artistArtwork).length ? { ...all, artistArtwork } : all
}

function catalogSource(profile: ServerProfile, category: ServerCategory): PageSource {
  const catalog = { key: `catalog:${category}`, stored: true, freshMs: DAY_MS }
  switch (category) {
    case 'albums': return {
      ...catalog,
      fetch: progress => completeCatalog(
        profile, offset => ({ kind: 'albums', order: 'name', offset, size: CATALOG_PAGE_SIZE }), progress,
      ),
    }
    case 'songs': return {
      ...catalog,
      fetch: progress => completeCatalog(
        profile, offset => ({ kind: 'songs', query: '', offset, size: CATALOG_PAGE_SIZE }), progress,
      ),
    }
    case 'artists': return { ...catalog, fetch: () => browseServer(profile.id, { kind: 'artists' }) }
    // 歌单和喜欢随时会在别的客户端里改动，打开时都要核对
    default: return { ...catalog, freshMs: MINUTE_MS, fetch: () => browseServer(profile.id, { kind: category }) }
  }
}

function requestSource(profile: ServerProfile, request: ServerBrowseRequest): PageSource {
  const detail = request.kind === 'album' || request.kind === 'playlist' || request.kind === 'artist'
  return {
    key: `page:${JSON.stringify(request)}`,
    stored: detail,
    freshMs: request.kind === 'artist' ? DAY_MS : MINUTE_MS,
    fetch: () => browseServer(profile.id, request),
  }
}

export function loadServerCatalog(profile: ServerProfile, category: ServerCategory, options?: LoadOptions): Promise<ServerPage> {
  return loadPage(profile, catalogSource(profile, category), options)
}

/** 上次的目录快照，过期也照样返回：断网时仍能浏览 */
export async function cachedServerCatalog(profile: ServerProfile, category: ServerCategory): Promise<ServerPage | null> {
  return (await snapshotOf(profile, catalogSource(profile, category)))?.page ?? null
}

export function loadServerPage(profile: ServerProfile, request: ServerBrowseRequest, options?: LoadOptions): Promise<ServerPage> {
  return loadPage(profile, requestSource(profile, request), options)
}

export async function cachedServerPage(profile: ServerProfile, request: ServerBrowseRequest): Promise<ServerPage | null> {
  return (await snapshotOf(profile, requestSource(profile, request)))?.page ?? null
}
