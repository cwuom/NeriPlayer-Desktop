import { invoke } from '@tauri-apps/api/core'
import { ref, watch } from 'vue'
import { desktopLyricsOpen } from '@/modules/desktopLyrics/bridge'
import type { PageReloadSession } from '@/modules/persistence/pageReload'
import { preloadedUserData } from '@/modules/persistence/userData'
import type { TrayWindowSnapshot } from '@/modules/playback/playerState'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import { isLinuxPlatform, isMacPlatform } from '@/modules/shortcuts/platform'
import { effectiveShortcuts, toAccelerator } from '@/modules/shortcuts/bindings'
import type { AutoSyncDeadlines } from '@/modules/sync/autoSyncTimers'
import { useAuthStore } from '@/stores/auth'
import { useBiliVideoPartsStore } from '@/stores/biliVideoParts'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useDownloadStore } from '@/stores/download'
import { useLanStore } from '@/stores/lan'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { usePlaybackStatsStore } from '@/stores/playbackStats'
import { usePlayerStore } from '@/stores/player'
import { useRoamingStore } from '@/stores/roaming'
import { useSettingsStore } from '@/stores/settings'
import { useSyncStore } from '@/stores/sync'
import { useUpdateStore } from '@/stores/update'
import { createLogger } from '@/utils/logger'
import { hasPageWork } from '@/modules/persistence/pageWork'

const log = createLogger('tray')
// 合并快速重开和连续的托盘操作，也给托盘快照的防抖发布留出时间。
const RELEASE_DELAY_MS = 750
// WebKitGTK 销毁窗口后仍可能保留旧渲染进程。连续播放复用隐藏页，短暂停顿也不重建。
const LINUX_PLAYBACK_IDLE_MS = 60_000
// 设置或播放状态没保存成功时不释放；按退避重试，一次临时失败不会让页面一直留在内存里。
const RETRY_DELAYS_MS = [2_000, 5_000, 15_000, 60_000]

type ViewState = Pick<TrayWindowSnapshot, 'route' | 'nowPlaying'>

export interface LightweightModeSources {
  view: () => ViewState
  /** 平台听歌记录当前这首已累计的收听，没有开启同步时为 null */
  playHistoryListenedMs: () => number | null
  playHistoryStartedAtMs: () => number | null
  /** 自动同步没到期的延时任务。页面释放后计时器随之消失，交给原生端带到重建的页面 */
  syncDeadlines: () => AutoSyncDeadlines
  /** B 站听歌记录的进度心跳只在页面里发送 */
  playHistoryNeedsPage: () => boolean
}

function globalShortcutActions() {
  const settings = useSettingsStore()
  const actions: Record<string, string> = {}
  if (!settings.globalShortcutsEnabled) return actions

  const bindings = effectiveShortcuts(settings.shortcutBindings, 'global')
  for (const [action, combo] of Object.entries(bindings)) {
    const accelerator = toAccelerator(combo)
    // 与系统快捷键注册一致，重复组合只认第一个动作。
    if (accelerator) actions[accelerator] ??= action
  }
  return actions
}

/** 其他软件读取歌词时，取词和随后的逐字、译文补全要在页面里做完；曲目和进度由原生端给 */
function lyricsStillArriving() {
  if (!useSettingsStore().localLyricsApiEnabled) return false
  const lyrics = useCurrentLyricsStore()
  return lyrics.pending || lyrics.improving
}

function needsPlaybackController(sources: LightweightModeSources) {
  const settings = useSettingsStore()
  const player = usePlayerStore()
  if (player.isLoadingAudio || player.sleepTimerMode) return true
  if (isLinuxPlatform && player.isPlaying) return true
  // 起播看门狗、B 站自动跳过只在页面里运行
  if (player.needsPageForPlayback() || sources.playHistoryNeedsPage()) return true
  // 删除当前队列项后，选中项已经改变，原生引擎可能还在播放上一首。
  const track = player.currentTrack
  if (player.isPlaying && track && player.loadedPlaybackTrackKey !== loadedPlaybackTrackKey(track)) return true
  if (desktopLyricsOpen.value || (isMacPlatform && settings.showMenuBarLyrics) || lyricsStillArriving()) return true
  // 建房、加入房间的请求还在途时 roomId 仍为空，连接中也要保留页面
  return useListenTogetherStore().isInSession || useLanStore().active || useLanStore().starting
}

function hasPendingTasks() {
  // 重建后登录状态还没读回时，心动补歌这类要登录的工作都还没开始，这时释放就一直轮不到它们
  if (!useAuthStore().statusChecked) return true
  // 分 P 视频收藏在等用户选择整集还是单集
  return hasPageWork() || !!useBiliVideoPartsStore().collection
    || useDownloadStore().runningDownloadCount > 0
    || useSyncStore().isSyncing
    || !!useAuthStore().loggingIn
    || useUpdateStore().busy
}

function windowSnapshot(sources: LightweightModeSources, msUntilPlayCount: number | null): TrayWindowSnapshot {
  const player = usePlayerStore()
  return {
    ...sources.view(),
    playback: { ...player.trayPlaybackState(), roaming: useRoamingStore().session() },
    msUntilPlayCount,
    statsSettledAtMs: Date.now(),
    playHistoryListenedMs: sources.playHistoryListenedMs(),
    playHistoryStartedAtMs: sources.playHistoryStartedAtMs(),
    syncDeadlines: sources.syncDeadlines(),
    longFormTrack: useSettingsStore().rememberLongFormProgress ? player.currentTrack : null,
    stagedUpdate: useUpdateStore().stagedForTray(),
  }
}

/** 返回 true 表示保存失败、需要稍后重试 */
async function releaseWindow(sources: LightweightModeSources, cancelled: () => boolean): Promise<boolean> {
  const settings = useSettingsStore()
  const player = usePlayerStore()
  const stats = usePlaybackStatsStore()
  const generation = player.playbackGenerationFloor()
  const [settingsSaved, playbackState] = await Promise.all([
    settings.persistNow(),
    player.flushForTray(),
  ])
  if (cancelled()) return false
  if (!settingsSaved || !playbackState) return true
  // 保存期间开始了新的播放请求：起播状态变化会让 watch 重新安排释放
  if (player.playbackGenerationFloor() !== generation) return false

  // 统计结算、播放进度和听歌记录在同一时刻取值，原生端从这一刻接着算收听
  const handOff = stats.handOffToTray()
  const snapshot = windowSnapshot(sources, handOff.msUntilPlayCount)
  let released = false
  try {
    await handOff.saved
    if (cancelled()) return false
    released = await invoke<boolean>('release_main_window', {
      snapshot,
      playbackState,
      stats: handOff.session,
      shortcuts: globalShortcutActions(),
    })
  } finally {
    // 没有释放（取消或原生端拒绝）时，这段收听仍由页面结算
    if (!released) stats.resumeAfterTrayHandOff()
  }
  return false
}

/** 依赖主页面的工作结束后再释放。切歌、托盘控制唤醒的隐藏页面也走同一路径。 */
export function useLightweightMode(sources: LightweightModeSources) {
  const settings = useSettingsStore()
  const inTray = ref(false)

  function enterTray() {
    inTray.value = settings.closeToTray && settings.lightweightMode
  }

  function cancelRelease() {
    inTray.value = false
  }

  function canRelease() {
    if (!inTray.value || !settings.closeToTray || !settings.lightweightMode) return false
    return !needsPlaybackController(sources) && !hasPendingTasks()
  }

  if (preloadedUserData()?.trayRestore?.hidden) enterTray()
  watch(canRelease, (ready, _, onCleanup) => {
    if (!ready) return
    let cancelled = false
    let timer: ReturnType<typeof setTimeout> | undefined
    const attempt = (failures: number, delayMs: number) => {
      timer = setTimeout(() => {
        releaseWindow(sources, () => cancelled)
          .then((retry) => {
            if (!retry || cancelled) return
            log.warn('could not save before releasing the main window, retrying')
            attempt(failures + 1, RETRY_DELAYS_MS[Math.min(failures, RETRY_DELAYS_MS.length - 1)])
          })
          .catch(error => log.warn('main window release failed:', error))
      }, delayMs)
    }
    attempt(0, isLinuxPlatform && usePlayerStore().currentTrack ? LINUX_PLAYBACK_IDLE_MS : RELEASE_DELAY_MS)
    onCleanup(() => {
      cancelled = true
      clearTimeout(timer)
    })
  }, { immediate: true })

  /** 页面重新加载前的会话，先结算统计再取。局域网房间接管时引擎放的是房间音频，不能当成本机播放接回 */
  function reloadSession(): PageReloadSession | null {
    const lan = useLanStore()
    if (lan.active || lan.starting) return null
    const stats = usePlaybackStatsStore()
    const snapshot = windowSnapshot(sources, stats.msUntilPlayCount())
    // 重新加载后不再在一起听的房间里，接着放就会按本机规则自动切歌；与主动离开房间一样先停下
    if (useListenTogetherStore().isInSession) snapshot.playback.generation = null
    return { snapshot, playbackState: usePlayerStore().stateForReload(), pendingStats: stats.unconfirmedSessions() }
  }

  return { enterTray, cancelRelease, reloadSession }
}
