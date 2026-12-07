import { reactive } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { TrackInfo } from '@/types/track'
import type { HomeSectionState } from '@/modules/library/neteaseHome'

/** 版权音乐榜：热门榜与原创榜，对应接口 list_type 1 和 2 */
export type BiliMusicRankType = 'hot' | 'original'
export const BILI_MUSIC_RANK_TYPES: readonly { type: BiliMusicRankType; labelKey: string }[] = [
  { type: 'hot', labelKey: 'home.bili_music_rank_hot' },
  { type: 'original', labelKey: 'home.bili_music_rank_original' },
]
const RANK_LIST_TYPES: Record<BiliMusicRankType, number> = { hot: 1, original: 2 }

/** 只在内存里缓存 10 分钟（对齐 Android BiliMusicHomeRepository）；空榜不缓存 */
export const BILI_MUSIC_CACHE_TTL_MS = 10 * 60 * 1000

export const BILI_MUSIC_RANK_SECTION = { key: 'bili_music_rank', kind: 'songs', titleKey: 'home.bili_music_rank', icon: 'leaderboard' } as const
export const BILI_MUSIC_HOT_SECTION = { key: 'bili_music_hot', kind: 'songs', titleKey: 'home.bili_music_hot', icon: 'library_music' } as const

export interface BiliMusicRankPeriod {
  id: number
  periodNumber: number
  publishTimeSec: number
}

export interface BiliMusicRankSnapshot {
  period: BiliMusicRankPeriod | null
  tracks: TrackInfo[]
}

interface CacheEntry<T> {
  value: T
  fetchedAt: number
}

const rankCache = new Map<BiliMusicRankType, CacheEntry<BiliMusicRankSnapshot>>()
let hotCache: CacheEntry<TrackInfo[]> | null = null
const inflight = new Map<string, Promise<unknown>>()

function freshValue<T>(entry: CacheEntry<T> | null | undefined, now: number): T | null {
  return entry && now - entry.fetchedAt <= BILI_MUSIC_CACHE_TTL_MS ? entry.value : null
}

export function cachedBiliMusicRank(type: BiliMusicRankType, now = Date.now()): BiliMusicRankSnapshot | null {
  return freshValue(rankCache.get(type), now)
}

export function cachedBiliMusicHot(now = Date.now()): TrackInfo[] | null {
  return freshValue(hotCache, now)
}

export function clearBiliMusicHomeCache() {
  rankCache.clear()
  hotCache = null
  inflight.clear()
}

/** 首页激活和刷新可能同时触发，同一份数据只发一次请求：榜单每次加载都要逐条补全官方 MV */
function coalesce<T>(key: string, load: () => Promise<T>): Promise<T> {
  const running = inflight.get(key) as Promise<T> | undefined
  if (running) return running
  const promise = load().finally(() => inflight.delete(key))
  inflight.set(key, promise)
  return promise
}

function nonnegative(value: unknown): number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : 0
}

function parsePeriod(raw: unknown): BiliMusicRankPeriod | null {
  if (!raw || typeof raw !== 'object') return null
  const period = raw as Record<string, unknown>
  const id = nonnegative(period.id)
  return id > 0 ? { id, periodNumber: nonnegative(period.periodNumber), publishTimeSec: nonnegative(period.publishTimeSec) } : null
}

function parseTracks(raw: unknown): TrackInfo[] {
  return Array.isArray(raw) ? raw.map(normalizeTrack) : []
}

export function loadBiliMusicRank(type: BiliMusicRankType, force = false): Promise<BiliMusicRankSnapshot> {
  const cached = force ? null : cachedBiliMusicRank(type)
  if (cached) return Promise.resolve(cached)
  return coalesce(`rank:${type}`, async () => {
    const raw = await invoke<{ period?: unknown; tracks?: unknown } | null>('get_bili_music_rank', { listType: RANK_LIST_TYPES[type] })
    const snapshot = { period: parsePeriod(raw?.period), tracks: parseTracks(raw?.tracks) }
    if (snapshot.tracks.length) rankCache.set(type, { value: snapshot, fetchedAt: Date.now() })
    return snapshot
  })
}

export function loadBiliMusicHot(force = false): Promise<TrackInfo[]> {
  const cached = force ? null : cachedBiliMusicHot()
  if (cached) return Promise.resolve(cached)
  return coalesce('hot', async () => {
    const tracks = parseTracks(await invoke<unknown>('get_bili_music_hot'))
    if (tracks.length) hotCache = { value: tracks, fetchedAt: Date.now() }
    return tracks
  })
}

function emptySection(): HomeSectionState {
  return { songs: [], playlists: [], loading: false, error: null }
}

/** 命中缓存时直接显示，不闪加载态 */
function beginSectionLoad(section: HomeSectionState, cached: unknown) {
  if (!cached) Object.assign(section, { loading: true, error: null })
}

/** 已有内容时刷新失败不打断显示，只有空分区才显示错误 */
function showSectionError(section: HomeSectionState, error: unknown) {
  if (!section.songs.length) section.error = String(error)
}

/**
 * 首页「Bilibili 音乐榜」「Bilibili 音乐热门」两个分区（对齐 Android HomeViewModel）：两者互不阻塞，
 * 过时的请求按代际丢弃；切换榜单先清掉上一个榜，避免期数和曲目串榜；已有内容时刷新失败不打断显示
 */
export function createBiliMusicHome() {
  const state = reactive({
    rankType: 'hot' as BiliMusicRankType,
    rankPeriod: null as BiliMusicRankPeriod | null,
    rank: emptySection(),
    hot: emptySection(),
  })
  let rankGeneration = 0, hotGeneration = 0

  async function loadRank(force = false) {
    const type = state.rankType, generation = ++rankGeneration
    const cached = force ? null : cachedBiliMusicRank(type)
    beginSectionLoad(state.rank, cached)
    try {
      const snapshot = cached ?? await loadBiliMusicRank(type, force)
      if (generation !== rankGeneration) return
      state.rankPeriod = snapshot.period
      Object.assign(state.rank, { songs: snapshot.tracks, error: null })
    } catch (error) {
      if (generation === rankGeneration) showSectionError(state.rank, error)
    } finally {
      if (generation === rankGeneration) state.rank.loading = false
    }
  }

  async function loadHot(force = false) {
    const generation = ++hotGeneration
    const cached = force ? null : cachedBiliMusicHot()
    beginSectionLoad(state.hot, cached)
    try {
      const tracks = cached ?? await loadBiliMusicHot(force)
      if (generation === hotGeneration) Object.assign(state.hot, { songs: tracks, error: null })
    } catch (error) {
      if (generation === hotGeneration) showSectionError(state.hot, error)
    } finally {
      if (generation === hotGeneration) state.hot.loading = false
    }
  }

  function selectRankType(type: BiliMusicRankType) {
    if (state.rankType === type) return
    state.rankType = type
    state.rankPeriod = null
    Object.assign(state.rank, emptySection())
    void loadRank()
  }

  /** 国际化模式下不显示 B 站音乐：丢掉进行中的请求和已显示的内容 */
  function reset() {
    rankGeneration++
    hotGeneration++
    state.rankPeriod = null
    Object.assign(state.rank, emptySection())
    Object.assign(state.hot, emptySection())
  }

  function refresh(force = false) {
    return Promise.all([loadRank(force), loadHot(force)])
  }

  return { state, refresh, loadRank, loadHot, selectRankType, reset }
}
