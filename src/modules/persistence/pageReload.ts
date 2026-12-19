// 主页面被重新加载（Windows 上 WebView2 的 F5 / Ctrl+R）时交接播放会话
//
// 页面没了，原生进程和播放引擎都还在，歌也照常在放。离开前把会话留在 sessionStorage，
// 新页面向引擎核对后按轻量模式重建页面的同一条路径接回来，界面才不会显示暂停而声音还在放
import { invoke } from '@tauri-apps/api/core'
import type { PlaybackSessionInput, TrayWindowSnapshot } from '@/modules/playback/playerState'
import { createLogger } from '@/utils/logger'
import { preloadedUserData } from './userData'

const log = createLogger('page-reload')

const PAGE_RELOAD_KEY = 'neri:page-reload'

type StorageLike = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>

/** 离开时的会话。写数据库和上报统计都要等原生端确认，页面等不到，没确认的部分由新页面接手 */
export interface PageReloadSession {
  snapshot: TrayWindowSnapshot
  /** 离开那一刻的播放状态；queue 为 null 表示这份队列已确认入库。随机顺序按队列下标记录，两者必须同一版 */
  playbackState: Record<string, unknown> | null
  /** 已上报、还没确认入库的收听 */
  pendingStats: PlaybackSessionInput[]
}

interface EngineState {
  is_playing: boolean
  position_ms: number
  duration_ms: number
  loaded_generation: number | null
  ended: boolean
  speed: number
}

function store(session: PageReloadSession, storage: StorageLike): boolean {
  try {
    storage.setItem(PAGE_RELOAD_KEY, JSON.stringify(session))
    return true
  } catch (error) {
    log.warn('could not keep the playback session for the reloaded page:', error)
    return false
  }
}

/** 问不到引擎时按没有装载处理：新页面接不回，会停掉旧请求，而不是放着声音不管 */
const UNKNOWN_ENGINE: EngineState = {
  is_playing: false, position_ms: 0, duration_ms: 0, loaded_generation: null, ended: false, speed: 1,
}

/** 页面离开时同步写入。sessionStorage 只在这个窗口里有效，重启应用后不会误用上一次的会话 */
export function savePageReload(session: PageReloadSession, storage: StorageLike = globalThis.sessionStorage) {
  if (store(session, storage)) return
  // 没入库的队列大到放不下：不带队列就不能接着放，只让新页面停掉旧请求
  const { snapshot } = session
  const stopOnly = { ...snapshot, playback: { ...snapshot.playback, generation: null } }
  store({ ...session, snapshot: stopOnly, playbackState: null }, storage)
}

function readPageReload(storage: StorageLike): PageReloadSession | null {
  try {
    const session = JSON.parse(storage.getItem(PAGE_RELOAD_KEY) ?? 'null') as PageReloadSession | null
    return session?.snapshot?.playback ? session : null
  } catch (error) {
    log.warn('could not read the playback session kept before the reload:', error)
    return null
  }
}

async function readEngine(): Promise<EngineState> {
  try {
    return await invoke<EngineState>('get_player_state')
  } catch (error) {
    log.warn('could not read the engine state after a reload:', error)
    return UNKNOWN_ENGINE
  }
}

/**
 * 重新加载期间听到的时长，算法与托盘的 played_ms 一致：进度按倍速换算回墙钟时长，再以墙钟时长为上限。
 * 期间播完或停下的，只算到停下那一刻
 */
function listenedSince(snapshot: TrayWindowSnapshot, engine: EngineState): number {
  const advanced = Math.max(0, engine.position_ms - snapshot.playback.positionMs)
  const elapsed = Math.max(0, Date.now() - snapshot.statsSettledAtMs)
  return Math.min(Math.round(advanced / Math.max(0.1, engine.speed)), elapsed)
}

/**
 * 启动快照取回之后、创建 store 之前调用；原生端从托盘重建页面时带着自己的会话，以它为准。
 * 这里不删除会话：页面还没挂载就又被刷新时，下一个页面要靠同一份再接一次。
 * 接回按播放代际核对、统计按编号去重，重复接不会出错
 */
export async function adoptPageReload(storage: StorageLike = globalThis.sessionStorage): Promise<void> {
  const session = readPageReload(storage)
  if (!session) return
  const engine = await readEngine()
  const userData = preloadedUserData()
  if (!userData || userData.trayRestore) return
  const { snapshot, playbackState, pendingStats } = session
  if (playbackState) {
    userData.playbackState = { ...playbackState, queue: playbackState.queue ?? userData.playbackState?.queue }
  }
  userData.trayRestore = {
    snapshot,
    loadedGeneration: engine.loaded_generation,
    positionMs: engine.position_ms,
    durationMs: engine.duration_ms,
    isPlaying: engine.is_playing,
    ended: engine.ended,
    elapsedMs: listenedSince(snapshot, engine),
    hidden: false,
    pageReload: { pendingStats },
  }
}

/** 播放器和统计都已接手、离页保存也装好之后调用；此后再刷新由这个页面重新交出会话 */
export function finishPageReload(storage: StorageLike = globalThis.sessionStorage) {
  try {
    storage.removeItem(PAGE_RELOAD_KEY)
  } catch (error) {
    log.warn('could not drop the playback session kept before the reload:', error)
  }
}
