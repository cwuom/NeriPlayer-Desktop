// 主页面被重新加载（Windows 上 WebView2 的 F5 / Ctrl+R）时交接播放会话
//
// 页面没了，原生进程和播放引擎都还在，歌也照常在放。离开前把会话留在 sessionStorage，
// 新页面向引擎核对后按轻量模式重建页面的同一条路径接回来，界面才不会显示暂停而声音还在放
import { invoke } from '@tauri-apps/api/core'
import type { TrayRestore, TrayWindowSnapshot } from '@/modules/playback/playerState'
import { createLogger } from '@/utils/logger'
import { preloadedUserData } from './userData'

const log = createLogger('page-reload')

const PAGE_RELOAD_KEY = 'neri:page-reload'

type StorageLike = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>

interface EngineState {
  is_playing: boolean
  position_ms: number
  duration_ms: number
  loaded_generation: number | null
  ended: boolean
}

/** 页面离开时同步写入。sessionStorage 只在这个窗口里有效，重启应用后不会误用上一次的会话 */
export function savePageReload(snapshot: TrayWindowSnapshot, storage: StorageLike = globalThis.sessionStorage) {
  try {
    storage.setItem(PAGE_RELOAD_KEY, JSON.stringify(snapshot))
  } catch (error) {
    log.warn('could not keep the playback session for the reloaded page:', error)
  }
}

/** 取出即删除：同一份会话只接回一次 */
function takePageReload(storage: StorageLike): TrayWindowSnapshot | null {
  const raw = storage.getItem(PAGE_RELOAD_KEY)
  if (raw === null) return null
  storage.removeItem(PAGE_RELOAD_KEY)
  const snapshot = JSON.parse(raw) as TrayWindowSnapshot | null
  return snapshot?.playback ? snapshot : null
}

/** 刷新前的会话加上引擎此刻的状态；不是刷新出来的页面返回 undefined */
async function restoreAfterPageReload(
  storage: StorageLike,
): Promise<TrayRestore | undefined> {
  try {
    const snapshot = takePageReload(storage)
    if (!snapshot) return undefined
    const engine = await invoke<EngineState>('get_player_state')
    return {
      snapshot,
      loadedGeneration: engine.loaded_generation,
      positionMs: engine.position_ms,
      durationMs: engine.duration_ms,
      isPlaying: engine.is_playing,
      ended: engine.ended,
      // 重新加载的这一小段歌一直在放，接着算进同一次收听
      elapsedMs: engine.is_playing ? Math.max(0, Date.now() - snapshot.statsSettledAtMs) : 0,
      hidden: false,
      pageReload: true,
    }
  } catch (error) {
    log.warn('could not restore the playback session after a reload:', error)
    return undefined
  }
}

/** 启动快照取回之后、创建 store 之前调用；原生端从托盘重建页面时带着自己的会话，以它为准 */
export async function adoptPageReload(storage: StorageLike = globalThis.sessionStorage): Promise<void> {
  const restore = await restoreAfterPageReload(storage)
  const userData = preloadedUserData()
  if (userData && restore) userData.trayRestore ??= restore
}
