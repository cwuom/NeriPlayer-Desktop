// 听歌记录同步接入：把设置开关和播放器状态交给上报器，请求经后端命令发出
import { invoke } from '@tauri-apps/api/core'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import {
  PlatformPlayHistoryReporter,
  resolveBiliPlayHistoryTarget,
  watchPlatformPlayHistory,
  type BiliPlayHistoryTarget,
  type PlatformPlayHistoryPort,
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

/** 返回值停止同步，放弃排队和在途的上报 */
export function installPlatformPlayHistorySync(): () => void {
  const settings = useSettingsStore()
  const player = usePlayerStore()
  return watchPlatformPlayHistory(
    {
      flags: () => ({ netease: settings.neteasePlayHistorySyncEnabled, bili: settings.biliPlayHistorySyncEnabled }),
      player: () => ({ track: player.currentTrack, playing: player.isPlaying, positionMs: player.positionMs }),
    },
    () => new PlatformPlayHistoryReporter({ port, songKey: track => `${track.source ?? ''}:${track.id}` }),
  )
}
