<script setup lang="ts">
import {
  ref, computed, nextTick, onErrorCaptured, onMounted, onUnmounted, watch,
  type ComponentInternalInstance, type ComponentPublicInstance,
} from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { usePlayerStore, displayAlbum } from '@/stores/player'
import { usePlaybackStatsStore } from '@/stores/playbackStats'
import { installGlobalShortcuts, runShortcutAction, type ShortcutActions } from '@/modules/shortcuts/globalShortcuts'
import {
  applySystemShortcuts, clearSystemShortcuts, listenGlobalMouseShortcuts, pressReachedPageShortcuts,
} from '@/modules/shortcuts/systemShortcuts'
import { detectPlatform } from '@/utils/platform'
import { shortcutRecording } from '@/modules/shortcuts/recording'
import { closeDesktopLyricsWindow, desktopLyricsOpen, openDesktopLyricsWindow } from '@/modules/desktopLyrics/bridge'
import { installDesktopLyricsBridge } from '@/integrations/desktopLyrics'
import { installLyricsApi } from '@/integrations/lyricsApi'
import { installTrayBridge } from '@/integrations/tray'
import { installTrackMoodRecognition } from '@/integrations/trackMood'
import { installMods } from '@/integrations/mods'
import { useWordAlignmentStore } from '@/stores/neural/wordAlignment'
import {
  installPlatformPlayHistorySync, playHistoryListenedMs, playHistoryNeedsPage, playHistoryStartedAtMs,
} from '@/integrations/platformPlayHistory'
import { closeHidesToTray, quitApp } from '@/integrations/closeBehavior'
import { useLightweightMode } from '@/integrations/lightweightMode'
import { finishPageReload, savePageReload } from '@/modules/persistence/pageReload'
import { preloadedUserData } from '@/modules/persistence/userData'
import { trayPlayHistoryResumeMs } from '@/modules/playback/playerState'
import { AutoSyncTimers, type AutoSyncTimer } from '@/modules/sync/autoSyncTimers'
import { syncFrequencyDelayMs, useSyncStore } from '@/stores/sync'
import { useAuthStore } from '@/stores/auth'
import { useRecommendStore } from '@/stores/recommend'
import { useSettingsStore } from '@/stores/settings'
import { claimFirstRunLinuxNotice } from '@/utils/linuxNotice'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { useI18n } from 'vue-i18n'
import { applyFontSettings } from '@/modules/settings/fonts'
import { LOW_PERFORMANCE_INTERVAL_MS, setFrameInterval } from '@/utils/frameLoop'
import { HISTORY_CHANGED_EVENT } from '@/stores/history'
import { useLikedSongsStore } from '@/stores/likedSongs'
import { useDownloadStore } from '@/stores/download'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { convertFileSrc, invoke, isTauri } from '@tauri-apps/api/core'
import { getCurrentWindow } from '@tauri-apps/api/window'
import AppBackgroundImage from '@/components/background/AppBackgroundImage.vue'
import MiniPlayer from '@/components/MiniPlayer.vue'
import MiniPlayerPanels from '@/components/player/MiniPlayerPanels.vue'
import NowPlaying from '@/components/NowPlaying.vue'
import SideNav from '@/components/SideNav.vue'
import { animateSidebarShift } from '@/modules/layout/sidebarMotion'
import AppToast from '@/components/AppToast.vue'
import ModOverlays from '@/components/mods/ModOverlays.vue'
import ModBarButtons from '@/components/mods/places/ModBarButtons.vue'
import type { PlayerPage } from '@/stores/mods/screen/navigation'
import BiliVideoPartsDialog from '@/components/bilibili/BiliVideoPartsDialog.vue'
import UpdateDialog from '@/components/UpdateDialog.vue'
import SyncUpgradeDialog from '@/components/SyncUpgradeDialog.vue'
import GraphicsCompatNotice from '@/components/graphics/GraphicsCompatNotice.vue'
import { useUpdateStore } from '@/stores/update'
import { useRoamingStore } from '@/stores/roaming'
import TitleBar from '@/components/TitleBar.vue'
import i18n, { setLocale } from '@/i18n'
import { useToastStore } from '@/stores/toast'
import { applyTheme } from '@/utils/theme'
import { applyThemeColor, setBackgroundTint } from '@/utils/themeColor'
import { applyTextScale } from '@/modules/settings/textScale'
import { installHistoryNavigation } from '@/integrations/historyNavigation'
import { installScrolledState } from '@/integrations/scrolledState'
import { getTrackCoverUrl } from '@/utils/trackCover'
import { muteToggledVolume } from '@/utils/volume'
import { applyDynamicColorFromCover, applyDynamicColorFromSeed, clearDynamicColor, resolveSystemAccentSeed } from '@/utils/colorExtractor'
import { createLogger } from '@/utils/logger'
import { hasVisiblePlaybackSession } from '@/modules/playback/playbackRequest'
import { useUpcomingLyricsPrefetch } from '@/composables/useUpcomingLyricsPrefetch'
import { CoverFlight, type CoverSnapshot } from '@/modules/layout/coverFlight'
import { keepPagePosition, slidePageIn, slidePageOut } from '@/modules/layout/pageSlide'

// 根类 platform-mac / platform-windows / platform-linux 驱动平台样式分支（如 macOS 更高的
// --titlebar-height，红绿灯垂直居中）；窗口在 mount 后才显示，不会闪
document.documentElement.classList.add(`platform-${detectPlatform()}`)

const appLog = createLogger('app')
const player = usePlayerStore()
const settingsStore = useSettingsStore()
watch(
  () => [settingsStore.appFontFamily, settingsStore.lyricFontFamily] as const,
  ([appFontFamily, lyricFontFamily]) => applyFontSettings(appFontFamily, lyricFontFamily),
  { immediate: true },
)
// Low performance mode is a global rendering preference, applied as soon as the main
// window mounts instead of waiting for the settings page to be opened. The three per-frame
// animations (background shader, lyrics, waveform) share one scheduler, so capping the
// frame rate is a single call here.
watch(
  () => settingsStore.lowPerformanceMode,
  on => setFrameInterval(on ? LOW_PERFORMANCE_INTERVAL_MS : 0),
  { immediate: true },
)
const likedSongs = useLikedSongsStore()
const route = useRoute()
const router = useRouter()
useUpcomingLyricsPrefetch()
// 漫游要在任何页面、收进托盘再重建后都能接着补歌，不能等首页挂载才创建
useRoamingStore()
const trayRestore = preloadedUserData()?.trayRestore
const isNowPlayingOpen = ref(!!trayRestore?.snapshot.nowPlaying && player.hasPlaybackSession)
const autoSyncTimers = new AutoSyncTimers(runAutoSync)
autoSyncTimers.restore(trayRestore?.snapshot.syncDeadlines)
const lightweightMode = useLightweightMode({
  view: () => ({ route: route.fullPath, nowPlaying: isNowPlayingOpen.value }),
  playHistoryListenedMs,
  playHistoryStartedAtMs,
  syncDeadlines: () => autoSyncTimers.deadlines(),
  playHistoryNeedsPage,
})
let uninstallShortcuts: (() => void) | null = null
let uninstallGlobalMouseShortcuts: (() => void) | null = null
let uninstallHistoryNavigation: (() => void) | null = null
let uninstallScrolledState: (() => void) | null = null
let stopSystemShortcuts: (() => void) | null = null
let uninstallDesktopLyrics: (() => void) | null = null
let uninstallLyricsApi: (() => void) | null = null
let uninstallMods: Promise<() => void> | null = null
const contentRef = ref<HTMLElement | null>(null)
const miniPlayerRef = ref<InstanceType<typeof MiniPlayer> | null>(null)
const miniPlayerPanelsRef = ref<InstanceType<typeof MiniPlayerPanels> | null>(null)
const nowPlayingRef = ref<InstanceType<typeof NowPlaying> | null>(null)
const nowPlayingMotionState = ref<'opening' | 'closing' | null>(null)
// NVIDIA + WebKitGTK：整页滑入/滑出会重绘巨大图层并闪烁，改为瞬时切换
// NVIDIA + WebKitGTK: sliding the full-screen layer repaints a huge area and
// flickers, so switch instantly instead.
const nvidiaCompat = ref(false)
const linuxNoticeOpen = ref(false)
const { t } = useI18n()
const lastCoverSnapshot = ref<{ trackId: string; src: string } | null>(null)

const hasMiniPlayer = computed(() => hasVisiblePlaybackSession(
  player.hasPlaybackSession,
  player.currentTrack?.id,
))
const isNowPlayingMotionActive = computed(() => nowPlayingMotionState.value !== null)
// 播放页完全盖住之后，下面的页面才停止渲染、不再接受焦点。两件事都要重算整页样式，
// 放在滑入动画开始的那一刻做，动画起步会顿一下
const isPageCovered = computed(() => isNowPlayingOpen.value && !isNowPlayingMotionActive.value)
const skipMiniEnter = ref(false)
const miniTransitionName = computed(() => skipMiniEnter.value ? 'mini-none' : 'mini-enter')
let nowPlayingMotionTimer: ReturnType<typeof setTimeout> | null = null
// 封面在播放条和播放页之间飞；连点时下一段从飞到一半的位置接着走
let coverFlight: CoverFlight | null = null

/** 在改完开合状态之后调用：落点要等这次刷新才挂载 */
function flyCover(
  from: CoverSnapshot | null | undefined,
  source: HTMLElement | null | undefined,
  landing: () => HTMLElement | null | undefined,
) {
  const start = coverFlight && !coverFlight.finished ? coverFlight.snapshot() : from
  coverFlight?.dispose()
  const flight = coverFlight = CoverFlight.launch(start ?? null)
  if (!flight) return
  // 离场的那一边还会显示一会儿，封面已经飞走了，不能留一张在原地。那边随后就卸载，不用还原
  if (source) source.dataset.coverLanding = ''
  void nextTick(() => {
    const target = landing()
    if (target) void flight.land(target)
    else flight.dispose()
  })
}

function scheduleNowPlayingMotionCleanup(delay = nvidiaCompat.value ? 0 : 620) {
  if (nowPlayingMotionTimer) {
    clearTimeout(nowPlayingMotionTimer)
  }
  nowPlayingMotionTimer = setTimeout(() => {
    nowPlayingMotionTimer = null
    nowPlayingMotionState.value = null
  }, delay)
}

async function openNowPlaying() {
  if (!hasMiniPlayer.value) return
  const from = miniPlayerRef.value?.getCoverSnapshot()
  const source = miniPlayerRef.value?.coverElement()
  keepPagePosition()
  nowPlayingMotionState.value = 'opening'
  scheduleNowPlayingMotionCleanup()
  isNowPlayingOpen.value = true
  flyCover(from, source, () => nowPlayingRef.value?.coverElement())
}

// 播放页里的组件挂载失败后，外层 <transition> 之后的每次更新都会因为它没有渲染结果而抛错，
// 整个界面就此卡住：关掉播放页，并换 key 重建这层 transition
const nowPlayingBoundaryKey = ref(0)

function failedToMountInNowPlaying(instance: ComponentPublicInstance | null): boolean {
  let current: ComponentInternalInstance | null = instance?.$ ?? null
  if (!current || current.isMounted) return false
  for (; current; current = current.parent) {
    if (current.type === NowPlaying) return true
  }
  return false
}

onErrorCaptured((error, instance) => {
  if (!failedToMountInNowPlaying(instance)) return
  appLog.error('now playing failed to mount:', error)
  isNowPlayingOpen.value = false
  nowPlayingMotionState.value = null
  nowPlayingBoundaryKey.value++
  useToastStore().error(i18n.global.t('player.now_playing_failed'))
  return false
})

async function closeNowPlaying() {
  if (!isNowPlayingOpen.value && nowPlayingMotionState.value !== 'opening') return
  const from = nowPlayingRef.value?.getCoverSnapshot()
  const source = nowPlayingRef.value?.coverElement()
  if (from?.src && player.currentTrack?.id) {
    lastCoverSnapshot.value = {
      trackId: player.currentTrack.id,
      src: from.src,
    }
  }
  nowPlayingMotionState.value = 'closing'
  scheduleNowPlayingMotionCleanup()
  skipMiniEnter.value = true
  isNowPlayingOpen.value = false
  flyCover(from, source, () => miniPlayerRef.value?.coverElement())
  await nextTick()
  requestAnimationFrame(() => { skipMiniEnter.value = false })
}

/** 模组要看播放页的某一处。封面和歌词在同一页里；播放页没开时，队列用迷你播放器的那一个 */
async function showPlayerPage(page: PlayerPage) {
  if (page === 'queue') (isNowPlayingOpen.value ? nowPlayingRef : miniPlayerPanelsRef).value?.openQueue()
  else if (!isNowPlayingOpen.value) await openNowPlaying()
}

const miniCoverFallbackSrc = computed(() => {
  const snapshot = lastCoverSnapshot.value
  if (!snapshot || snapshot.trackId !== player.currentTrack?.id) return ''
  return snapshot.src
})

// 背景图片
// 旧版直接引用原图路径，资源作用域外的图片重启后会丢失：启动时复制进应用数据目录
async function adoptManagedBackgroundImage() {
  const uri = settingsStore.backgroundImageUri
  if (!uri || /^https?:/i.test(uri)) return
  try {
    const managed = await invoke<string>('import_background_image', { source: uri })
    if (managed !== uri && settingsStore.backgroundImageUri === uri) settingsStore.backgroundImageUri = managed
  } catch (error) {
    appLog.warn('Custom background could not be copied:', error)
  }
}

const bgImageSrc = computed(() => {
  const uri = settingsStore.backgroundImageUri
  if (!uri) return ''
  return /^https?:/i.test(uri) ? uri : convertFileSrc(uri)
})
watch(
  () => [!!bgImageSrc.value, settingsStore.enhancedAdvancedBlur, settingsStore.enhancedAdvancedBlurRadius] as const,
  ([active, glass, radius]) => {
    const root = document.documentElement
    root.classList.toggle('has-custom-bg', active)
    root.classList.toggle('enhanced-blur', active && glass)
    root.style.setProperty('--glass-blur', `${radius}px`)
  },
  { immediate: true },
)

// 对齐 Android：数据变更后短暂延迟，给连续操作留出合并时间
const DEBOUNCE_SYNC_MS = 5_000
// 长音频进度播放时每 15 秒写一次：比写入间隔长，连续播放时不同步，暂停或停下后再同步
const HISTORY_PROGRESS_SETTLE_MS = 30_000
const PERIODIC_SYNC_MS = 60 * 60 * 1000
let unlistenPlaylistChanged: UnlistenFn | null = null
let unlistenPlaylistUsage: UnlistenFn | null = null
let unlistenCloseRequested: UnlistenFn | null = null
let uninstallTray: (() => void) | null = null
let uninstallPlayHistorySync: (() => void) | null = null
let uninstallTrackMood: (() => void) | null = null

// 设置改动要等一小段时间才落盘，退出前立即写一次；还没读完设置时写会把默认值盖上去
function saveSettingsBeforeExit() {
  return settingsStore.isHydrated ? settingsStore.persistNow() : undefined
}

function handleBeforeUnload(event: Event) {
  void player.flushPlayerState()
  // 结算最后一段收听，否则关窗前听的时长会丢
  void usePlaybackStatsStore().flushFinal()
  void saveSettingsBeforeExit()
  // beforeunload 之后页面不一定真的离开，只在 pagehide 时交出播放会话
  const session = event.type === 'pagehide' ? lightweightMode.reloadSession() : null
  if (session) savePageReload(session)
}

function flushBeforeExit() {
  return Promise.allSettled([player.flushPlayerState(), usePlaybackStatsStore().flushFinal(), saveSettingsBeforeExit()])
}

// 关窗流程进行中：重复的关闭请求不再触发落盘
let closeFlushing = false

// 主窗口的隐藏由 Rust 侧完成（关闭 = 收进托盘）；这里必须 preventDefault，
// 否则 JS 侧会接着 destroy 窗口。关闭即退出时落盘后再结束进程
async function handleCloseRequested(event: { preventDefault: () => void }) {
  event.preventDefault()
  if (closeFlushing) return
  closeFlushing = true
  try {
    if (await closeHidesToTray(settingsStore.closeToTray)) {
      lightweightMode.enterTray()
      await flushBeforeExit()
    } else {
      await quitApp(flushBeforeExit)
    }
  } catch {
    // 落盘失败不阻塞
  } finally {
    closeFlushing = false
  }
}

function scheduleDebouncedSync() {
  const syncStore = useSyncStore()
  // 这一轮同步的快照里没有这次修改，等它结束后补一轮
  if (syncStore.isSyncing) {
    syncStore.requestFollowUpSync()
    return
  }

  autoSyncTimers.reschedule('debounce', DEBOUNCE_SYNC_MS)
}

function runAutoSync(timer: AutoSyncTimer) {
  if (timer !== 'periodic') {
    triggerSilentSync()
    return
  }
  autoSyncTimers.schedule('periodic', PERIODIC_SYNC_MS)
  void useSyncStore().syncAuto(true)
}

function refreshOnLaunch() {
  // 自动同步（配置开启且已配置），静默模式
  void useSyncStore().syncAuto(true)

  // 云端歌单先用上次的缓存显示，这里在后台按已登录的账号各刷新一份，进音乐库时就是新的。
  // 关了国际化就没有 YouTube 入口，不去请求它
  const authStore = useAuthStore()
  const recommend = useRecommendStore()
  const prefetched = settingsStore.internationalizationEnabled
    ? ['netease', 'bilibili', 'youtube'] as const
    : ['netease', 'bilibili'] as const
  for (const platform of prefetched) {
    if (authStore[platform].loggedIn) void recommend.ensureUserPlaylists(platform, { quiet: true })
  }
  if (authStore.netease.loggedIn) void recommend.ensureUserAlbums({ quiet: true })
}

function triggerSilentSync() {
  const syncStore = useSyncStore()
  if (syncStore.isSyncing) {
    syncStore.requestFollowUpSync()
    return
  }
  void syncStore.syncAuto(true)
}

function scheduleHistorySync(event: Event) {
  const type = (event as CustomEvent<{ type?: string }>).detail?.type
  // 同步自己写回的历史不需要再同步一次
  if (type === 'sync') return
  const syncStore = useSyncStore()

  if (!(
    (syncStore.github.configured && syncStore.github.autoSync) ||
    (syncStore.webdav.configured && syncStore.webdav.autoSync)
  )) return

  const delay = syncFrequencyDelayMs(syncStore.syncFrequency)
  if (delay === 0) {
    if (type === 'progress') {
      autoSyncTimers.reschedule('historyProgress', HISTORY_PROGRESS_SETTLE_MS)
      return
    }
    autoSyncTimers.cancel('historyProgress')
    triggerSilentSync()
    return
  }

  // 批量窗口从第一条修改开始计时；每次播放都重新计时的话，连续听歌时永远等不到同步
  autoSyncTimers.schedule('historyBatch', delay)
}

// 滚动位置保持（UI-009）：.content 是各路由共享的滚动容器，keep-alive 只缓存组件状态、
// 不保存该容器的 scrollTop。这里在离开时按 route.name 记录、进入时恢复：
// keep-alive 页（home/explore/library）恢复原滚动，其余页归零，避免"新页从上一页偏移量开始"
const KEEP_ALIVE_ROUTE_NAMES = ['home', 'explore', 'library']
const _scrollPositions = new Map<string, number>()
let _prevRouteName = route.name as string | undefined
let pendingScrollTop = 0
watch(() => route.fullPath, () => {
  // flush:'pre'——此刻 DOM 尚未切换，contentRef.scrollTop 仍是离开页的真实滚动量
  if (_prevRouteName && contentRef.value) {
    _scrollPositions.set(_prevRouteName, contentRef.value.scrollTop)
  }
  const entering = route.name as string | undefined
  _prevRouteName = entering
  pendingScrollTop = entering && KEEP_ALIVE_ROUTE_NAMES.includes(entering)
    ? _scrollPositions.get(entering) ?? 0
    : 0
}, { flush: 'pre' })
// out-in 过渡要等离开页淡出后才插入新页；在 enter 钩子里滚动，才作用在新页上
function restoreContentScroll() {
  contentRef.value?.scrollTo({ top: pendingScrollTop, left: 0 })
}

// 侧栏收放或改宽度：布局已经切到新宽度，这里补上过渡。NVIDIA 兼容模式不动画整页，直接到位
function onSidebarShift(nav: HTMLElement, from: number, instant: boolean) {
  const content = contentRef.value
  if (!content) return
  animateSidebarShift(
    { from, to: content.offsetLeft, nav, content, miniPlayer: miniPlayerRef.value?.$el as HTMLElement | undefined },
    instant || nvidiaCompat.value || window.matchMedia('(prefers-reduced-motion: reduce)').matches,
  )
}

// 动态取色：跟随封面主题色。解析当前深浅色，供令牌生成使用
function resolveDynamicIsDark(): boolean {
  const mode = settingsStore.darkMode
  if (mode === 'dark') return true
  if (mode === 'light') return false
  return window.matchMedia('(prefers-color-scheme: dark)').matches
}

let systemAccentRequest = 0
let appliedSystemAccent = ''

/** 跟随系统强调色；探测是异步的，期间切了取色方式或又发起新探测时丢弃旧结果 */
async function applySystemAccent() {
  const request = ++systemAccentRequest
  const seed = await resolveSystemAccentSeed()
  if (request !== systemAccentRequest || settingsStore.colorMode !== 'system') return
  if (document.documentElement.classList.contains('theme-ripple-active')) return
  const dark = resolveDynamicIsDark()
  const key = seed ? `${seed.join(',')}|${dark}` : ''
  if (key && key === appliedSystemAccent) return
  appliedSystemAccent = key
  // 引擎不支持解析系统强调色时回退默认取色
  if (seed) applyDynamicColorFromSeed(seed, dark)
  else clearDynamicColor(dark)
}

// 切回窗口时重新读一次，用户在系统设置里换了强调色能跟上
function handleWindowFocus() {
  lightweightMode.cancelRelease()
  if (settingsStore.colorMode === 'system') void applySystemAccent()
}

// 取色方式、深浅色或封面变化时重算；default 或无封面则还原预设主题色
watch(
  () => [
    settingsStore.colorMode,
    settingsStore.darkMode,
    settingsStore.colorMode === 'cover' && player.hasPlaybackSession ? getTrackCoverUrl(player.currentTrack) : '',
  ] as const,
  ([mode, , cover]) => {
    systemAccentRequest++
    appliedSystemAccent = ''
    // 圆形扩散中由 theme 路径同步重算，避免圆外提前换色
    if (document.documentElement.classList.contains('theme-ripple-active')) return
    if (mode === 'system') {
      void applySystemAccent()
      return
    }
    const dark = resolveDynamicIsDark()
    if (mode === 'cover' && cover) {
      void applyDynamicColorFromCover(cover, dark)
      return
    }
    clearDynamicColor(dark)
  },
)

// 启动时初始化：加载同步配置 + 检查登录状态 + 自动同步
let updateCheckTimer: ReturnType<typeof setTimeout> | null = null

onMounted(async () => {
  const damagedDatabase = preloadedUserData()?.damagedDatabase
  if (damagedDatabase) {
    useToastStore().error(i18n.global.t('library.database_damaged', { file: damagedDatabase }), 15_000)
  }

  // NVIDIA + WebKitGTK 下整页 opacity/transform 过渡会触发大面积重绘并闪烁；
  // 后端确认是 NVIDIA 后加类，让 CSS 把路由切换降为瞬时切换（不动画整页）。
  // Full-page opacity/transform transitions repaint a large area and flicker on
  // WebKitGTK + NVIDIA; after the backend confirms NVIDIA, add a class that makes
  // route switches instant instead of animating the whole page.
  if (detectPlatform() === 'linux') {
    void invoke<{ nvidia: boolean }>('get_linux_graphics_compat')
      .then((compat) => {
        if (compat.nvidia) {
          nvidiaCompat.value = true
          document.documentElement.classList.add('nvidia-compat')
        }
      })
      .catch(() => { /* 旧后端或非 Linux：保持默认过渡 */ })

    // Linux 端整条渲染栈都建立在 WebKitGTK 上（2.54 起还整体换过合成器）：页面切换可能
    // 闪一下、性能也可能明显差，动态背景的闪烁更是光敏性癫痫风险。首次运行给一次总
    // 提示，并把动态背景默认关掉——它不是“体验问题”，是安全默认。
    // The whole Linux rendering stack sits on WebKitGTK (which swapped its compositor in
    // 2.54): page switches can flash, performance can be poor, and the dynamic
    // background's flicker is a photosensitivity risk. The first run shows one notice and
    // starts with the background off — a safety default, not a cosmetic one.
    void claimFirstRunLinuxNotice().then((firstRun) => {
      if (!firstRun) return
      settingsStore.dynamicBackground = false
      linuxNoticeOpen.value = true
    })
  }
  uninstallLyricsApi = installLyricsApi()
  uninstallDesktopLyrics = installDesktopLyricsBridge({
    openSettings: () => {
      if (isNowPlayingOpen.value) void closeNowPlaying()
      // 带上时间戳：已经在设置页时也能再次跳到桌面歌词分区
      void router.push({ name: 'settings', query: { section: 'desktop_lyrics', focus: 'desktop-lyrics', at: String(Date.now()) } })
    },
  })
  const syncStore = useSyncStore()
  const authStore = useAuthStore()
  window.addEventListener('beforeunload', handleBeforeUnload)
  window.addEventListener('pagehide', handleBeforeUnload)
  // 播放统计和媒体键在首曲之前接入，托盘也可以启动刚恢复的队列
  usePlaybackStatsStore().attach(trayRestore)
  finishPageReload()
  uninstallPlayHistorySync = installPlatformPlayHistorySync(
    trayPlayHistoryResumeMs(trayRestore, player.loadedPlaybackTrackKey),
    trayRestore?.snapshot.playHistoryStartedAtMs,
  )
  uninstallTrackMood = installTrackMoodRecognition()
  uninstallMods = installMods()
  // 自己跟着当前歌词和播放状态走，没有界面显示歌词时什么都不做
  useWordAlignmentStore()
  if (isTauri()) player.initEvents()
  // 启动后稍等再检查更新，不和首屏加载、恢复播放抢网络；从托盘重建页面不是新的启动
  if (isTauri() && !trayRestore) updateCheckTimer = setTimeout(() => void useUpdateStore().checkOnLaunch(), 8_000)
  // Rust 配置是启动后的规范来源，本地影子只负责首屏快速显示
  const shortcutActions: ShortcutActions = {
    togglePlay: () => void player.togglePlayPause(),
    next: () => void player.next(),
    previous: () => void player.previous(),
    seekBy: (deltaMs) => {
      if (!player.hasPlaybackSession) return
      const target = Math.max(0, Math.min(player.durationMs, player.positionMs + deltaMs))
      void player.seekTo(target)
    },
    adjustVolume: (delta) => {
      void player.setVolume(Math.max(0, Math.min(1, player.volume + delta)))
    },
    toggleMute: () => void player.setVolume(muteToggledVolume(player.volume)),
    toggleNowPlaying: () => {
      if (isNowPlayingOpen.value) void closeNowPlaying()
      else if (player.hasPlaybackSession) void openNowPlaying()
    },
    closeOverlay: () => {
      if (!isNowPlayingOpen.value) return false
      void closeNowPlaying()
      return true
    },
    focusSearch: () => {
      const focusInput = () => requestAnimationFrame(() => {
        const input = document.querySelector<HTMLInputElement>('[data-shortcut-search]')
        input?.focus()
        input?.select()
      })
      // 页面自己有搜索框（首页、探索页、设置）时直接聚焦，不能重新 push 把 ?q= 冲掉
      const searchable = ['explore', 'home', 'settings'].includes(String(router.currentRoute.value.name))
      if (searchable && !isNowPlayingOpen.value) focusInput()
      else void router.push({ name: 'explore' }).then(focusInput)
    },
    toggleShuffle: () => player.toggleShuffle(),
    cycleRepeat: () => player.toggleRepeatMode(),
    toggleLike: () => {
      likedSongs.requestToggleTrack(player.currentTrack)
    },
    toggleDesktopLyrics: () => {
      const toggle = desktopLyricsOpen.value ? closeDesktopLyricsWindow() : openDesktopLyricsWindow()
      void toggle.catch(() => useToastStore().error(i18n.global.t('player.desktop_lyrics_failed')))
    },
    showWindow: () => {
      void invoke('reveal_main_window').catch(() => { /* 浏览器开发模式没有原生窗口 */ })
    },
    // 覆盖所有实际存在的弹层根类，弹层打开时不响应全局播放快捷键（UI-002）
    isOverlayOpen: () => document.querySelector(
      '.m3-dialog-overlay, .dialog-overlay, .context-menu-overlay, .atp-overlay, .lt-overlay, .queue-overlay, .comments-overlay, .home-panel-overlay, .debug-dialog-overlay, .lsd-overlay, .mod-dialog-overlay, .np-more-overlay, .cover-preview',
    ) !== null,
  }
  uninstallShortcuts = installGlobalShortcuts(
    shortcutActions,
    () => settingsStore.shortcutBindings,
    () => settingsStore.globalShortcutsEnabled,
  )
  uninstallGlobalMouseShortcuts = listenGlobalMouseShortcuts(
    shortcutActions,
    () => settingsStore.shortcutBindings,
    () => settingsStore.globalShortcutsEnabled,
  )
  // 在第一次 await 之前发起所有播放、托盘和快捷键监听，重建窗口时才能接到待处理的事件。
  uninstallTray = installTrayBridge({
    openNowPlaying: () => void openNowPlaying(),
    onShow: lightweightMode.cancelRelease,
    onShortcut: (action, pressedAt) => {
      if (!pressReachedPageShortcuts(pressedAt)) runShortcutAction(action, shortcutActions)
    },
    quit: () => quitApp(flushBeforeExit),
  })
  try {
    unlistenCloseRequested = await getCurrentWindow().onCloseRequested(handleCloseRequested)
  } catch {
    // 浏览器开发模式没有原生窗口事件时依赖 pagehide/beforeunload
  }
  // 背景图模式下吸顶栏只在正文滚到它下面时才显示玻璃
  if (contentRef.value) uninstallScrolledState = installScrolledState(contentRef.value)
  // 鼠标侧键 / Alt+←→：后退时先收起播放页，再走路由历史。
  // 必须在快捷键之后注册：按键或侧键绑了快捷键时由快捷键先 preventDefault 认领，历史导航据此让位
  uninstallHistoryNavigation = installHistoryNavigation({
    back: () => {
      if (isNowPlayingOpen.value) void closeNowPlaying()
      else router.back()
    },
    forward: () => { if (!isNowPlayingOpen.value) router.forward() },
  })
  stopSystemShortcuts = watch(
    () => [settingsStore.shortcutBindings, settingsStore.globalShortcutsEnabled, shortcutRecording.value] as const,
    ([bindings, enabled, recording]) => void applySystemShortcuts(bindings, enabled && !recording, shortcutActions),
    { immediate: true },
  )

  await settingsStore.hydrate()
  // 背景偏色要先于强调色写入，首帧就用用户的偏色，不会先闪一次默认色调
  setBackgroundTint({ tint: settingsStore.backgroundTint, strength: settingsStore.backgroundTintStrength }, false)
  applyTextScale(settingsStore.textScale)
  watch(() => settingsStore.textScale, value => applyTextScale(value))
  watch(
    () => [settingsStore.backgroundTint, settingsStore.backgroundTintStrength] as const,
    ([tint, strength]) => setBackgroundTint({ tint, strength }),
  )
  applyTheme(settingsStore.darkMode, false)
  applyThemeColor(settingsStore.themeColor, undefined, false)
  // 首屏在预设主题之后应用动态取色，避免被 applyThemeColor 覆盖
  if (settingsStore.colorMode === 'cover') {
    const cover = player.hasPlaybackSession ? getTrackCoverUrl(player.currentTrack) : ''
    if (cover) void applyDynamicColorFromCover(cover, resolveDynamicIsDark())
  } else if (settingsStore.colorMode === 'system') {
    void applySystemAccent()
  }
  window.addEventListener('focus', handleWindowFocus)
  setLocale(settingsStore.locale, false)
  void adoptManagedBackgroundImage()
  if (!trayRestore) await player.applyPersistedSettings()
  if (!trayRestore && route.name === 'home' && settingsStore.defaultScreen !== 'home') {
    await router.replace({ name: settingsStore.defaultScreen })
  }
  try {
    await invoke('set_bypass_proxy', { bypass: settingsStore.bypassProxy })
  } catch {
    // 浏览器开发模式没有 Rust bridge 时忽略
  }

  // 并行加载
  await Promise.allSettled([
    syncStore.loadConfigs(),
    authStore.checkStatus(),
    likedSongs.start(),
  ])

  // 从托盘重建的页面接着上一个页面的计时；释放期间到期的同步在这里立即补上
  autoSyncTimers.schedule('periodic', PERIODIC_SYNC_MS)
  autoSyncTimers.start()

  // 账号状态就绪后再接着下上次没下完的任务（解析地址需要登录态）
  void useDownloadStore().resumePendingDownloads().catch(error => appLog.warn('Resume pending downloads failed:', error))

  // 轻量模式下切歌、媒体键都会重建页面，启动时的同步和预取只在真正启动、或用户主动刷新页面时跑一次
  if (!trayRestore || trayRestore.pageReload) refreshOnLaunch()

  // 监听后端 playlists-changed 事件，防抖触发自动同步；同步自己写回的歌单带 "sync" 标记，不再触发
  unlistenPlaylistChanged = await listen<string | null>('playlists-changed', (event) => {
    if (event.payload === 'sync') return
    scheduleDebouncedSync()
  })
  // 打开歌单的记录写进了同步扩展段（对齐 Android recordOpen 之后 triggerSync）
  unlistenPlaylistUsage = await listen('playlist-usage-changed', () => scheduleDebouncedSync())

  // 监听前端播放历史变更事件，触发历史自动同步
  window.addEventListener(HISTORY_CHANGED_EVENT, scheduleHistorySync)
})

onUnmounted(() => {
  if (updateCheckTimer) clearTimeout(updateCheckTimer)
  void uninstallMods?.then(stop => stop())
  uninstallDesktopLyrics?.()
  uninstallDesktopLyrics = null
  uninstallLyricsApi?.()
  uninstallLyricsApi = null
  void player.flushPlayerState()
  uninstallShortcuts?.()
  uninstallShortcuts = null
  uninstallGlobalMouseShortcuts?.()
  uninstallGlobalMouseShortcuts = null
  uninstallHistoryNavigation?.()
  uninstallHistoryNavigation = null
  uninstallScrolledState?.()
  uninstallScrolledState = null
  stopSystemShortcuts?.()
  stopSystemShortcuts = null
  void clearSystemShortcuts()
  window.removeEventListener('beforeunload', handleBeforeUnload)
  window.removeEventListener('pagehide', handleBeforeUnload)
  window.removeEventListener('focus', handleWindowFocus)
  coverFlight?.dispose()
  if (nowPlayingMotionTimer) clearTimeout(nowPlayingMotionTimer)
  autoSyncTimers.dispose()
  likedSongs.stop()
  window.removeEventListener(HISTORY_CHANGED_EVENT, scheduleHistorySync)
  if (unlistenPlaylistChanged) unlistenPlaylistChanged()
  if (unlistenPlaylistUsage) unlistenPlaylistUsage()
  if (unlistenCloseRequested) unlistenCloseRequested()
  uninstallTray?.()
  uninstallTray = null
  uninstallPlayHistorySync?.()
  uninstallPlayHistorySync = null
  uninstallTrackMood?.()
  uninstallTrackMood = null
})
</script>

<template>
  <div class="app-layout">
    <!-- 自定义背景图 -->
    <AppBackgroundImage
      v-if="bgImageSrc"
      :src="bgImageSrc"
      :blur-px="settingsStore.backgroundImageBlur"
      :opacity="settingsStore.backgroundImageAlpha"
      :dim="settingsStore.backgroundImageDim"
    />
    <SideNav class="app-side-nav" :class="{ covered: isPageCovered }" :inert="isPageCovered || undefined" @shift="onSidebarShift" />
    <main
      ref="contentRef"
      class="content"
      :class="{ 'has-mini-player': hasMiniPlayer, covered: isPageCovered }"
      :inert="isPageCovered || undefined"
    >
      <!-- 顶栏这一行的窗口拖动区：吸附在滚动区顶部，页面的吸顶栏会盖在它上面并自带拖动区 -->
      <div class="content-drag-strip" data-tauri-drag-region aria-hidden="true" />
      <router-view v-slot="{ Component, route }">
        <transition name="fade" mode="out-in" @enter="restoreContentScroll">
          <keep-alive :include="['HomeView', 'ExploreView', 'LibraryView']">
            <component :is="Component" :key="route.path" />
          </keep-alive>
        </transition>
      </router-view>
    </main>

    <div class="content-gutter-glass" aria-hidden="true" />

    <!-- 播放页开合时压暗底层：用独立遮罩而不是给页面设透明度，页面里的玻璃卡片
         （backdrop-filter）不会因祖先透明度变化失去背景采样而闪烁 -->
    <div class="np-underlay-scrim" :class="{ 'np-underlay-scrim--visible': isNowPlayingOpen }" aria-hidden="true" />

    <!-- MiniPlayer 动画 -->
    <transition :name="miniTransitionName">
      <MiniPlayer
        v-if="hasMiniPlayer && !isNowPlayingOpen"
        ref="miniPlayerRef"
        :cover-fallback-src="miniCoverFallbackSrc"
        @expand="openNowPlaying()"
        @toggle-queue="miniPlayerPanelsRef?.toggleQueue()"
        @toggle-listen-together="miniPlayerPanelsRef?.toggleListenTogether()"
        @open-track-menu="miniPlayerPanelsRef?.openTrackMenu($event)"
      />
    </transition>
    <MiniPlayerPanels
      v-if="hasMiniPlayer && !isNowPlayingOpen"
      ref="miniPlayerPanelsRef"
      @expand="openNowPlaying()"
    />

    <!-- NowPlaying 全屏覆盖 -->
    <transition :key="nowPlayingBoundaryKey" :css="false" @enter="slidePageIn" @leave="slidePageOut">
      <NowPlaying
        v-if="isNowPlayingOpen"
        ref="nowPlayingRef"
        hide-header
        :transition-state="nowPlayingMotionState"
        @collapse="closeNowPlaying()"
      />
    </transition>

    <!-- 顶栏浮于所有内容之上，与播放器融合 -->
    <TitleBar
      :force-light="isNowPlayingOpen"
      :now-playing="isNowPlayingOpen"
      :show-now-playing-title="settingsStore.showNowPlayingTitle"
      :has-playback-session="player.hasPlaybackSession"
      :track-name="player.hasPlaybackSession ? player.currentTrack?.title : ''"
      :album-name="player.hasPlaybackSession && player.currentTrack?.album ? displayAlbum(player.currentTrack.album) : ''"
      :transitioning="isNowPlayingOpen || isNowPlayingMotionActive"
      :transition-state="nowPlayingMotionState"
      @collapse="closeNowPlaying()"
      @toggle-more="nowPlayingRef?.toggleMore?.()"
    >
      <template #actions><ModBarButtons place="player.top" /></template>
    </TitleBar>

    <M3Dialog
      :open="linuxNoticeOpen"
      icon="info"
      :title="t('settings.linux_notice_title')"
      :cancel-text="t('common.close')"
      :confirm-text="t('settings.linux_notice_ack')"
      @cancel="linuxNoticeOpen = false"
      @confirm="linuxNoticeOpen = false"
    >{{ t('settings.linux_notice_body') }}</M3Dialog>

    <ModOverlays @show-player="showPlayerPage" @leave-player="closeNowPlaying()" />
    <AppToast />
    <BiliVideoPartsDialog />
    <UpdateDialog />
    <SyncUpgradeDialog />
    <GraphicsCompatNotice />
  </div>
</template>

<style scoped lang="scss">
.app-layout {
  display: flex;
  width: 100%;
  height: 100%;
  overflow: hidden;
  position: relative;
  isolation: isolate;
}

.app-side-nav {
  z-index: 2;
}

/* 被播放页盖住时不渲染：里面的动画、模糊都不再占 CPU，滚动位置保留 */
.app-side-nav.covered,
.content.covered { content-visibility: hidden; }

/* 能滚动的容器在 WebKit 里单独占一张和正文一样长的画布，不渲染时也留着。
   改成不可滚动就会还回去，scrollTop 不变 */
.content.covered { overflow: hidden; }

.content {
  flex: 1;
  min-width: 0;
  /* 侧栏是绝对定位的，让出它宽度的 margin-left 在 global.scss 里随收放切换 */
  /* 内容区也铺到窗口顶边：顶栏这一行留给页面自己的吸顶栏（返回、搜索），
     没有吸顶栏的页面由 padding 让出这一行，再由 .content-drag-strip 提供拖动窗口的区域 */
  padding-top: var(--titlebar-height, 36px);
  max-height: 100%;
  overflow-y: auto;
  overflow-x: hidden;
  position: relative;
  z-index: 2;
  transition: padding-bottom 300ms var(--ease-standard);

  /* 缩小滚动视口，避免正文透过透明底栏，底部少量余量避开进度条热区 */
  &.has-mini-player {
    max-height: calc(100% - var(--mini-player-height, 76px));
    padding-bottom: 6px;
  }
}

.content-drag-strip {
  position: sticky;
  /* sticky 以 .content 的 padding 内沿为基准，上移一行才能贴住窗口顶边 */
  top: calc(-1 * var(--titlebar-height, 36px));
  z-index: 1;
  height: var(--titlebar-height, 36px);
  /* 不占布局：抵消 .content 的顶部 padding 正好落在顶栏这一行 */
  margin-top: calc(-1 * var(--titlebar-height, 36px));
  /* 没有自带吸顶栏的页面滚动时，内容从这一行下面经过；渐隐玻璃底由 global.scss 统一绘制 */
}

/* 滚动条那一列在滚动容器的内容区之外，顶栏画不到；在窗口层补一块同样的渐隐玻璃 */
.content-gutter-glass {
  position: absolute;
  top: 0;
  right: 0;
  z-index: 3;
  width: 10px;
  height: var(--titlebar-height, 36px);
  pointer-events: none;
}

.np-underlay-scrim {
  position: fixed;
  inset: 0;
  z-index: 150;
  background: rgb(0 0 0 / 0.45);
  opacity: 0;
  pointer-events: none;
  transition: opacity 200ms ease;

  &.np-underlay-scrim--visible {
    opacity: 1;
    /* 播放页要等第一帧画完才起步，遮罩晚一点跟上，不会先黑一下 */
    transition: opacity 360ms ease-in-out 80ms;
  }
}

/* MiniPlayer 入场退场：只动 transform/opacity，滤镜动画会让玻璃底栏逐帧重算模糊 */
.mini-enter-enter-active {
  transition: transform 350ms var(--ease-emphasized-decel),
              opacity 250ms var(--ease-decelerate);
}
.mini-enter-leave-active {
  transition: transform 200ms var(--ease-emphasized-accel),
              opacity 150ms var(--ease-accelerate);
}
.mini-enter-enter-from {
  transform: translateY(100%) scale(0.98);
  opacity: 0;
}
.mini-enter-leave-to {
  transform: translateY(100%);
  opacity: 0;
}
</style>
