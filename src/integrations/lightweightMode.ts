import { invoke } from '@tauri-apps/api/core'
import { ref, watch } from 'vue'
import { desktopLyricsOpen } from '@/modules/desktopLyrics/bridge'
import { preloadedUserData } from '@/modules/persistence/userData'
import type { TrayWindowSnapshot } from '@/modules/playback/playerState'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import { isMacPlatform } from '@/modules/shortcuts/platform'
import { effectiveShortcuts, toAccelerator } from '@/modules/shortcuts/bindings'
import { useAuthStore } from '@/stores/auth'
import { useDownloadStore } from '@/stores/download'
import { useLanStore } from '@/stores/lan'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { usePlaybackStatsStore } from '@/stores/playbackStats'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useSyncStore } from '@/stores/sync'
import { useUpdateStore } from '@/stores/update'
import { createLogger } from '@/utils/logger'

const log = createLogger('tray')
// 合并快速重开和连续的托盘操作，也给托盘快照的防抖发布留出时间。
const RELEASE_DELAY_MS = 750

type ViewState = Pick<TrayWindowSnapshot, 'route' | 'nowPlaying'>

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

function needsPlaybackController() {
  const settings = useSettingsStore()
  const player = usePlayerStore()
  if (player.isLoadingAudio || player.sleepTimerMode || player.heartbeatSearching) return true
  // 删除当前队列项后，选中项已经改变，原生引擎可能还在播放上一首。
  const track = player.currentTrack
  if (player.isPlaying && track && player.loadedPlaybackTrackKey !== loadedPlaybackTrackKey(track)) return true
  if (desktopLyricsOpen.value || (isMacPlatform && settings.showMenuBarLyrics)) return true
  return !!useListenTogetherStore().roomId || useLanStore().active || useLanStore().starting
}

function hasPendingTasks() {
  return useDownloadStore().runningDownloadCount > 0
    || useSyncStore().isSyncing
    || !!useAuthStore().loggingIn
    || useUpdateStore().busy
}

async function releaseWindow(view: () => ViewState, cancelled: () => boolean) {
  const player = usePlayerStore()
  const stats = usePlaybackStatsStore()
  const generation = player.playbackGenerationFloor()
  const [settingsSaved, playbackState] = await Promise.all([
    useSettingsStore().persistNow(),
    player.flushForTray(),
    stats.flushFinal(),
  ])
  if (!settingsSaved || !playbackState || cancelled()) return
  if (player.playbackGenerationFloor() !== generation) return

  const snapshot: TrayWindowSnapshot = {
    ...view(),
    playback: player.trayPlaybackState(),
    msUntilPlayCount: stats.msUntilPlayCount(),
  }
  await invoke('release_main_window', {
    snapshot,
    playbackState,
    stats: stats.traySession(),
    shortcuts: globalShortcutActions(),
  })
}

/** 依赖主页面的工作结束后再释放。切歌、托盘控制唤醒的隐藏页面也走同一路径。 */
export function useLightweightMode(view: () => ViewState) {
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
    return !needsPlaybackController() && !hasPendingTasks()
  }

  if (preloadedUserData()?.trayRestore?.hidden) enterTray()
  watch(canRelease, (ready, _, onCleanup) => {
    if (!ready) return
    let cancelled = false
    const timer = setTimeout(() => {
      void releaseWindow(view, () => cancelled).catch(error => log.warn('main window release failed:', error))
    }, RELEASE_DELAY_MS)
    onCleanup(() => {
      cancelled = true
      clearTimeout(timer)
    })
  }, { immediate: true })
  return { enterTray, cancelRelease }
}
