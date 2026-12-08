// 听歌记录同步接入：把设置开关和播放器状态交给上报器，请求经后端命令发出
import { invoke } from '@tauri-apps/api/core'
import { AUTH_CHANGED_EVENT, type AuthChangedDetail } from '@/stores/auth'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import {
  PlatformPlayHistoryReporter,
  resolveBiliPlayHistoryTarget,
  watchPlatformPlayHistory,
  type BiliPlayHistoryTarget,
  type PlatformPlayHistoryPort,
  type PlayHistoryPlatform,
} from '@/modules/playHistory/platformPlayHistoryReporter'

const port: PlatformPlayHistoryPort = {
  scrobbleNetease: request => invoke<boolean>('scrobble_netease_play', { ...request }),
  resolveBiliTarget: track => resolveBiliPlayHistoryTarget(
    track,
    ids => invoke<BiliPlayHistoryTarget | null>('resolve_bili_play_history_target', { ...ids }),
  ),
  reportBiliProgress: (target, playedSec) => invoke<boolean>('report_bili_play_heartbeat', { target, playedSec }),
  cancelInFlight: () => invoke('cancel_play_history_reports'),
}

const AUTH_PLATFORMS: ReadonlyMap<unknown, PlayHistoryPlatform> = new Map([['netease', 'netease'], ['bilibili', 'bili']])

/** 登录、登出、换 Cookie、导入了别的账号都会经 notifyAuthChanged 广播；只补齐资料时账号没换，计时照旧 */
export function subscribePlayHistoryAccountChanges(
  listener: (platform: PlayHistoryPlatform) => void,
  target: Pick<EventTarget, 'addEventListener' | 'removeEventListener'> = window,
): () => void {
  const handle = (event: Event) => {
    const detail = (event as CustomEvent<Partial<AuthChangedDetail> | undefined>).detail
    const platform = AUTH_PLATFORMS.get(detail?.platform)
    if (platform && detail?.accountChanged !== false) listener(platform)
  }
  target.addEventListener(AUTH_CHANGED_EVENT, handle)
  return () => target.removeEventListener(AUTH_CHANGED_EVENT, handle)
}

/** 返回值停止同步，放弃排队和在途的上报 */
export function installPlatformPlayHistorySync(): () => void {
  const settings = useSettingsStore()
  const player = usePlayerStore()
  return watchPlatformPlayHistory(
    {
      flags: () => ({ netease: settings.neteasePlayHistorySyncEnabled, bili: settings.biliPlayHistorySyncEnabled }),
      player: () => ({ track: player.currentTrack, playing: player.isPlaying, positionMs: player.positionMs }),
      accountChanges: listener => subscribePlayHistoryAccountChanges(listener),
    },
    () => new PlatformPlayHistoryReporter({ port, songKey: track => `${track.source ?? ''}:${track.id}` }),
  )
}
