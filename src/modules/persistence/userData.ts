// 前端用户状态（播放队列、播放历史、逐曲歌词偏移、「不喜欢」名单）的数据库持久化
//
// 启动时在创建 store 之前一次性拉取快照，store 仍可同步恢复；旧版 localStorage
// 数据按数据域导入一次。写入经串行队列发出，先发出的命令一定先落库
import { invoke } from '@tauri-apps/api/core'
import type { DislikeEntry } from '@/modules/netease/dislikedArtists'
import type { BiliVideoSkipRule } from '@/modules/playback/biliVideoSkip'
import type { TrayRestore } from '@/modules/playback/playerState'
import { createLogger } from '@/utils/logger'

const log = createLogger('user-data')

export const LEGACY_PLAYER_STATE_KEY = 'neri:player-state'
export const LEGACY_HISTORY_KEY = 'neri:play-history'
export const LEGACY_HISTORY_DELETIONS_KEY = 'neri:play-history-deletions'
export const LEGACY_LYRIC_OFFSETS_KEY = 'neri.lyric-user-offsets'
export const LEGACY_DISLIKED_SONGS_KEY = 'neri:heartbeat-disliked'

export interface PersistedHistory {
  entries: Array<{ track: unknown; playedAt: number }>
  deletions: Array<{ track: unknown; deletedAt: number }>
}

export interface UserDataSnapshot {
  playbackState: Record<string, unknown> | null
  trayRestore?: TrayRestore
  /** 数据库损坏后被另存的文件名，只在换成空库后的第一次加载里有 */
  damagedDatabase?: string
  history: PersistedHistory
  lyricOffsets: Record<string, number>
  biliVideoSkipRules?: BiliVideoSkipRule[]
  dislikes?: DislikeEntry[]
  migrated: {
    playbackState: boolean
    history: boolean
    lyricOffsets: boolean
    dislikedSongs: boolean
    /** 数据库还记着上次并进来的名单，旧位置清掉以后要再导入一次让它忘掉 */
    dislikedSongsRemembered?: boolean
  }
}

export interface LegacyUserData {
  playbackState: Record<string, unknown> | null
  history: PersistedHistory | null
  lyricOffsets: Record<string, number> | null
  dislikedSongs: string[] | null
}

type StorageLike = Pick<Storage, 'getItem' | 'removeItem'>

let snapshot: UserDataSnapshot | null = null
let legacyPlayerStateCleanupPending = false
let writeChain: Promise<unknown> = Promise.resolve()

function parseJson(storage: StorageLike, key: string): unknown {
  const raw = storage.getItem(key)
  if (raw === null) return undefined
  try {
    return JSON.parse(raw)
  } catch {
    return null
  }
}

function finiteInteger(value: unknown): number | undefined {
  const number = typeof value === 'number' ? value : Number.NaN
  return Number.isFinite(number) ? Math.round(number) : undefined
}

/**
 * 旧快照可能缺少 hasPlaybackSession：按恢复逻辑的旧版推断提前定型，
 * 数据库里只存明确的布尔值，恢复结果与直接读取旧快照一致
 */
export function normalizeLegacyPlaybackState(raw: unknown): Record<string, unknown> | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const state = raw as Record<string, unknown>
  const queue = Array.isArray(state.queue) ? state.queue : []
  const queueIndex = finiteInteger(state.queueIndex)
  const currentTrackId = typeof state.currentTrackId === 'string' && state.currentTrackId ? state.currentTrackId : undefined
  const currentTrackPlaylistKey = typeof state.currentTrackPlaylistKey === 'string' && state.currentTrackPlaylistKey
    ? state.currentTrackPlaylistKey
    : undefined
  let hasPlaybackSession: boolean
  if (typeof state.hasPlaybackSession === 'boolean') {
    hasPlaybackSession = state.hasPlaybackSession
  } else {
    const legacyWithoutSession = !currentTrackId && !currentTrackPlaylistKey
      && typeof state.queueIndex === 'number' && state.queueIndex < 0
    hasPlaybackSession = !legacyWithoutSession
  }
  const normalized: Record<string, unknown> = {
    queue,
    queueIndex: queueIndex ?? -1,
    hasPlaybackSession,
  }
  if (currentTrackId) normalized.currentTrackId = currentTrackId
  if (currentTrackPlaylistKey) normalized.currentTrackPlaylistKey = currentTrackPlaylistKey
  if (typeof state.volume === 'number' && Number.isFinite(state.volume)) normalized.volume = state.volume
  if (typeof state.positionMs === 'number' && Number.isFinite(state.positionMs)) normalized.positionMs = state.positionMs
  if (typeof state.repeatMode === 'string') normalized.repeatMode = state.repeatMode
  if (typeof state.shuffleEnabled === 'boolean') normalized.shuffleEnabled = state.shuffleEnabled
  return normalized
}

function normalizeLegacyHistory(rawEntries: unknown, rawDeletions: unknown): PersistedHistory | null {
  if (rawEntries === undefined && rawDeletions === undefined) return null
  const entries = (Array.isArray(rawEntries) ? rawEntries : []).flatMap((entry) => {
    const item = entry as { track?: unknown; playedAt?: unknown; played_at?: unknown } | null
    const playedAt = finiteInteger(item?.playedAt ?? item?.played_at)
    return item?.track && playedAt && playedAt > 0 ? [{ track: item.track, playedAt }] : []
  })
  const deletions = (Array.isArray(rawDeletions) ? rawDeletions : []).flatMap((deletion) => {
    const item = deletion as { track?: unknown; deletedAt?: unknown; deleted_at?: unknown } | null
    const deletedAt = finiteInteger(item?.deletedAt ?? item?.deleted_at)
    return item?.track && deletedAt && deletedAt > 0 ? [{ track: item.track, deletedAt }] : []
  })
  return { entries, deletions }
}

function normalizeLegacyOffsets(raw: unknown): Record<string, number> | null {
  if (raw === undefined) return null
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {}
  const offsets: Record<string, number> = {}
  for (const [key, value] of Object.entries(raw as Record<string, unknown>)) {
    const offset = finiteInteger(typeof value === 'number' ? value : Number(value))
    if (key && offset) offsets[key] = offset
  }
  return offsets
}

/** 旧版的「不喜欢」歌曲只存曲目 id，从旧到新排列 */
function normalizeLegacyDislikedSongs(raw: unknown): string[] | null {
  if (!Array.isArray(raw)) return null
  return raw.filter((key): key is string => typeof key === 'string' && !!key.trim())
}

/** 读取旧版 localStorage 中的用户状态（只读，不删除） */
export function readLegacyUserData(storage: StorageLike): LegacyUserData {
  return {
    playbackState: normalizeLegacyPlaybackState(parseJson(storage, LEGACY_PLAYER_STATE_KEY)),
    history: normalizeLegacyHistory(
      parseJson(storage, LEGACY_HISTORY_KEY),
      parseJson(storage, LEGACY_HISTORY_DELETIONS_KEY),
    ),
    lyricOffsets: normalizeLegacyOffsets(parseJson(storage, LEGACY_LYRIC_OFFSETS_KEY)),
    dislikedSongs: normalizeLegacyDislikedSongs(parseJson(storage, LEGACY_DISLIKED_SONGS_KEY)),
  }
}

function otherDataMigrated(migrated: UserDataSnapshot['migrated']): boolean {
  return migrated.playbackState && migrated.history && migrated.lyricOffsets
}

function needsLegacyImport({ migrated }: UserDataSnapshot, legacy: LegacyUserData): boolean {
  return !otherDataMigrated(migrated) || !migrated.dislikedSongs
    || !!migrated.dislikedSongsRemembered || legacy.dislikedSongs !== null
}

/** 迁移过的数据域不再读旧位置。「不喜欢」名单例外：退回旧版时新标的歌还会写在那里 */
async function importLegacyUserData(loaded: UserDataSnapshot, legacy: LegacyUserData): Promise<UserDataSnapshot> {
  const { migrated } = loaded
  try {
    return await invoke<UserDataSnapshot>('import_legacy_user_data', {
      playbackState: migrated.playbackState ? null : legacy.playbackState,
      history: migrated.history ? null : legacy.history,
      lyricOffsets: migrated.lyricOffsets ? null : legacy.lyricOffsets,
      dislikedSongs: legacy.dislikedSongs,
    })
  } catch (error) {
    if (!otherDataMigrated(migrated)) throw error
    // 其余数据已经读出来了，只有名单留在旧位置等下次启动
    log.warn('disliked songs were not imported:', error)
    return { ...loaded, migrated: { ...migrated, dislikedSongs: false } }
  }
}

/**
 * 拉取数据库快照并完成旧数据迁移；没有 Rust 后端（浏览器开发模式）时返回 false，
 * 各 store 退回 localStorage
 */
export async function preloadUserData(storage: StorageLike | undefined = globalThis.localStorage): Promise<boolean> {
  try {
    let loaded = await invoke<UserDataSnapshot>('load_user_data_snapshot')
    const { damagedDatabase, trayRestore } = loaded
    if (storage) {
      const legacy = readLegacyUserData(storage)
      if (needsLegacyImport(loaded, legacy)) loaded = await importLegacyUserData(loaded, legacy)
      // 设置迁移可能还要读取旧播放器快照里的音量，它在第一次成功写库后再删除
      if (loaded.migrated.history) {
        storage.removeItem(LEGACY_HISTORY_KEY)
        storage.removeItem(LEGACY_HISTORY_DELETIONS_KEY)
      }
      if (loaded.migrated.lyricOffsets) storage.removeItem(LEGACY_LYRIC_OFFSETS_KEY)
      if (loaded.migrated.dislikedSongs) storage.removeItem(LEGACY_DISLIKED_SONGS_KEY)
      legacyPlayerStateCleanupPending = loaded.migrated.playbackState
        && storage.getItem(LEGACY_PLAYER_STATE_KEY) !== null
    }
    // 导入后返回的快照里没有这两项：空库的提示，和从托盘重新打开时要恢复的页面
    snapshot = { ...loaded, ...(damagedDatabase && { damagedDatabase }), ...(trayRestore && { trayRestore }) }
    return true
  } catch (error) {
    log.warn('database unavailable, falling back to localStorage:', error)
    snapshot = null
    return false
  }
}

export function preloadedUserData(): UserDataSnapshot | null {
  return snapshot
}

export function hasUserDataBackend(): boolean {
  return snapshot !== null
}

/** 第一次成功写入播放队列后调用，删除已迁移的旧快照 */
export function finishLegacyPlayerStateCleanup(storage: StorageLike | undefined = globalThis.localStorage) {
  if (!legacyPlayerStateCleanupPending || !storage) return
  legacyPlayerStateCleanupPending = false
  storage.removeItem(LEGACY_PLAYER_STATE_KEY)
}

/** 串行发出持久化命令：异步命令在后端可能并发执行，这里保证落库顺序与调用顺序一致 */
export function persistUserData<T>(command: string, args: Record<string, unknown>): Promise<T> {
  const run = writeChain.then(() => invoke<T>(command, args))
  writeChain = run.catch(() => undefined)
  return run
}
