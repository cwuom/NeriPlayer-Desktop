// 听歌记录同步接入：把设置开关和播放器状态交给上报器，请求经后端命令发出
import { invoke } from '@tauri-apps/api/core'
import { watch } from 'vue'
import { AUTH_CHANGED_EVENT, type AuthChangedDetail } from '@/stores/auth'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import type { TrackInfo } from '@/types/track'
import { biliSubtitleHints } from '@/modules/lyrics/biliSubtitle'
import { scrobbleServerSong } from '@/modules/server/api'
import {
  PlatformPlayHistoryReporter,
  platformPlayHistoryTarget,
  resolveBiliPlayHistoryTarget,
  watchPlatformPlayHistory,
  type BiliPlayHistoryTarget,
  type PlatformPlayHistoryPort,
  type PlayHistoryPlatform,
  type PlayHistoryPlayerState,
} from '@/modules/playHistory/platformPlayHistoryReporter'

export const playHistoryPort: PlatformPlayHistoryPort = {
  // 服务器曲目自带配置编号，换账号等于换一套曲目，不需要后端会话来区分
  beginSession: async platform => platform === 'server' ? 0 : invoke<number | null>('begin_play_history_session', { platform }),
  endSession: async (platform, session) => platform === 'server' ? undefined : invoke('end_play_history_session', { platform, session }),
  scrobbleNetease: (request, session) => invoke<boolean>('scrobble_netease_play', { ...request, session }),
  resolveBiliTarget: track => resolveBiliPlayHistoryTarget(
    track,
    ids => invoke<BiliPlayHistoryTarget | null>('resolve_bili_play_history_target', { ...ids, hints: biliSubtitleHints(track) }),
  ),
  reportBiliProgress: (target, playedSec, session) =>
    invoke<boolean>('report_bili_play_heartbeat', { target, playedSec, session }),
  scrobbleServer: scrobbleServerSong,
}

export interface PlayHistoryPlayerSource {
  currentTrack: TrackInfo | null
  isPlaying: boolean
  isLoadingAudio: boolean
  positionMs: number
}

/** 交叉淡入切歌时新歌还在加载，播放器却仍报告在播；这段时间新歌还没出声，不算收听 */
export function playHistoryPlayerState(player: PlayHistoryPlayerSource): PlayHistoryPlayerState {
  return { track: player.currentTrack, playing: player.isPlaying && !player.isLoadingAudio, positionMs: player.positionMs }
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

let activeReporter: PlatformPlayHistoryReporter | null = null

/** 轻量模式释放页面前读取当前这首已累计的收听，没有开启同步时为 null */
export function playHistoryListenedMs(): number | null {
  return activeReporter?.listenedMs() ?? null
}

/** 当前这首开始收听的时刻，与上面的时长一起交给原生端暂存 */
export function playHistoryStartedAtMs(): number | null {
  return activeReporter?.startedAtMs() ?? null
}

/**
 * B 站进度心跳只在页面里定时发送，当前歌曲要往 B 站上报时轻量模式保留页面。
 * 只读响应式的设置和当前曲目，释放条件随之重新计算
 */
export function playHistoryNeedsPage(): boolean {
  const track = usePlayerStore().currentTrack
  return useSettingsStore().biliPlayHistorySyncEnabled && !!track && platformPlayHistoryTarget(track)?.platform === 'bili'
}

/**
 * 返回值停止同步，放弃排队和在途的上报。
 * @param resumeListenedMs 从托盘重建页面时，当前这首在释放前和释放期间已听的时长
 * @param resumeStartedAtMs 同上，这首开始收听的时刻
 */
export function installPlatformPlayHistorySync(resumeListenedMs = 0, resumeStartedAtMs?: number | null): () => void {
  const settings = useSettingsStore()
  const player = usePlayerStore()
  const stop = watchPlatformPlayHistory(
    {
      flags: () => ({
        netease: settings.neteasePlayHistorySyncEnabled,
        bili: settings.biliPlayHistorySyncEnabled,
        server: settings.serverPlayHistorySyncEnabled,
      }),
      player: () => playHistoryPlayerState(player),
      accountChanges: listener => subscribePlayHistoryAccountChanges(listener),
      trackEnds: listener => watch(
        () => player.nativeTrackEndCount,
        () => listener(player.nativeTrackEndPositionMs),
        { flush: 'sync' },
      ),
    },
    () => (activeReporter = new PlatformPlayHistoryReporter({
      port: playHistoryPort,
      songKey: track => `${track.source ?? ''}:${track.id}`,
    })),
  )
  if (resumeListenedMs > 0) {
    activeReporter?.resumeListening(resumeListenedMs, resumeStartedAtMs)
    // 计时线不采用随新歌一起到达的进度；补送一次，紧接着切歌时才知道这首听到了哪里
    const { track, playing, positionMs } = playHistoryPlayerState(player)
    activeReporter?.onPlayerState(track, playing, positionMs)
  }
  return () => {
    stop()
    activeReporter = null
  }
}
