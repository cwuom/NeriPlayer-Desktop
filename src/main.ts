import { createApp } from 'vue'
import { createLogger } from '@/utils/logger'
import { createPinia } from 'pinia'
import { createRouter, createWebHistory } from 'vue-router'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { invoke, isTauri } from '@tauri-apps/api/core'
import i18n, { setViewTransitionSupported } from './i18n'
import { initTheme } from './utils/theme'
import { detectPlatform } from './utils/platform'
import { installHostBackgroundSync } from './integrations/hostBackground'
import { preloadedUserData, preloadUserData } from './modules/persistence/userData'
import { adoptPageReload } from './modules/persistence/pageReload'
import { hasPageWork } from './modules/persistence/pageWork'
import { removeLegacyCacheBuckets } from './modules/persistence/persistentCache'
import { installNativeContextMenuPolicy } from './integrations/nativeContextMenu'
import { installZoomGuard } from './integrations/zoomGuard'
import { installDragClickGuard } from './integrations/dragClickGuard'
import { installRowKeys } from './integrations/rowKeys'
import { installMacTrafficLightAlignment } from './integrations/macTrafficLights'
import { installRangeFill } from './integrations/rangeFill'
import { installRenderRecovery } from './integrations/renderRecovery'
import { installBrokenPageRecovery } from './integrations/brokenPageRecovery'
import { createPageReloader } from './integrations/pageReloader'
import { installClipboardPasteGuard } from './integrations/clipboardPaste'
import { bootMainWindow, describeBootError, renderBootFailure } from './integrations/mainWindowBoot'
import { useSettingsStore } from './stores/settings'
import { restoreRoute } from './views/restoreRoute'
import { installUiScale } from './modules/settings/uiScale'
import '@fontsource-variable/fraunces'
import '@fontsource-variable/fraunces/wght-italic.css'
import '@fontsource-variable/geist-mono'
import '@fontsource-variable/caveat'
import './styles/global.scss'

// 在 DOM 挂载前应用主题（class 已在 index.html 内联脚本中预设）
initTheme()
setViewTransitionSupported(detectPlatform() !== 'linux')
installNativeContextMenuPolicy()
installZoomGuard()
installDragClickGuard()
installRowKeys()

const windowKind = new URLSearchParams(window.location.search).get('window')

async function mountWindow() {
  if (import.meta.env.DEV && !isTauri()) {
    const { installBrowserPreview } = await import('./dev/browserPreview')
    installBrowserPreview()
  }
  if (windowKind === 'desktop-lyrics') {
    const { default: DesktopLyricsView } = await import('./views/DesktopLyricsView.vue')
    createApp(DesktopLyricsView).use(i18n).mount('#app')
    return
  }
  if (windowKind === 'tray-popup') {
    const { default: TrayPopupView } = await import('./views/TrayPopupView.vue')
    createApp(TrayPopupView).use(i18n).mount('#app')
    return
  }

  const bootLog = createLogger('startup')
  await bootMainWindow({
    mount: mountMainWindow,
    // Vue 挂载完成后显示窗口，避免闪烁；挂载失败也要显示，否则窗口一直藏着像是打不开
    show: () => (isTauri() ? getCurrentWindow().show() : Promise.resolve()),
    onFailure: (error) => {
      bootLog.error('main window failed to mount:', describeBootError(error))
      const root = document.getElementById('app')
      if (root) renderBootFailure(root, error)
    },
    ready: mounted => (isTauri() ? invoke('startup_ready', { failed: !mounted }) : Promise.resolve()),
    stayInTray: () => (isTauri() ? invoke<boolean>('startup_stays_in_tray') : Promise.resolve(false)),
  })
}

async function mountMainWindow() {
  // 读数据和加载界面代码互不依赖，同时进行；它自己处理失败，不会抛错
  const userData = preloadUserData()
  const { default: App } = await import('./App.vue')
  const router = createRouter({
    history: createWebHistory(),
    routes: [
      { path: '/', name: 'home', meta: { section: 'home' }, component: () => import('./views/HomeView.vue') },
      { path: '/home/netease/:source(daily_recommend|personalized_new_songs|personalized|daily_resource|high_quality|hot_playlists|acg_playlists)', name: 'netease-home-list', meta: { section: 'home' }, component: () => import('./views/home/NeteaseHomeListView.vue') },
      { path: '/explore', name: 'explore', meta: { section: 'explore' }, component: () => import('./views/ExploreView.vue') },
      { path: '/library', name: 'library', meta: { section: 'library' }, component: () => import('./views/LibraryView.vue') },
      { path: '/settings', name: 'settings', meta: { section: 'settings' }, component: () => import('./views/SettingsView.vue') },
      { path: '/downloads', name: 'downloads', meta: { section: 'library' }, component: () => import('./views/DownloadsView.vue') },
      { path: '/recent', name: 'recent', meta: { section: 'library' }, component: () => import('./views/RecentView.vue') },
      { path: '/stats', name: 'playback-stats', meta: { section: 'library' }, component: () => import('./views/PlaybackStatsView.vue') },
      { path: '/playlist/netease/:id', name: 'netease-playlist', meta: { section: 'library' }, component: () => import('./views/NeteasePlaylistView.vue') },
      { path: '/album/netease/:id', name: 'netease-album', meta: { section: 'library' }, component: () => import('./views/NeteasePlaylistView.vue'), props: { isAlbum: true } },
      { path: '/library/netease-cloud', name: 'netease-cloud', meta: { section: 'library' }, component: () => import('./views/NeteasePlaylistView.vue'), props: { isCloud: true } },
      { path: '/artist/netease/:id', name: 'netease-artist', meta: { section: 'library' }, component: () => import('./views/NeteaseArtistView.vue') },
      { path: '/artist/bilibili/:mid', name: 'bili-artist', meta: { section: 'library' }, component: () => import('./views/BiliArtistView.vue') },
      { path: '/artist/youtube/:browseId', name: 'youtube-artist', meta: { section: 'library' }, component: () => import('./views/YouTubeArtistView.vue') },
      { path: '/playlist/bilibili/:mediaId', name: 'bili-playlist', meta: { section: 'library' }, component: () => import('./views/BiliPlaylistView.vue') },
      { path: '/playlist/youtube/:browseId', name: 'youtube-playlist', meta: { section: 'library' }, component: () => import('./views/YouTubePlaylistView.vue') },
      { path: '/playlist/local/:id', name: 'local-playlist', meta: { section: 'library' }, component: () => import('./views/LocalPlaylistView.vue') },
      { path: '/library/local-artist/:name', name: 'local-artist', meta: { section: 'library' }, component: () => import('./views/LocalArtistView.vue') },
      { path: '/library/hot/:period(week|month)', name: 'hot-playlist', meta: { section: 'library' }, component: () => import('./views/HotPlaylistView.vue') },
      { path: '/server/:profileId/album/:id', name: 'server-album', meta: { section: 'library' }, component: () => import('./views/server/ServerCollectionView.vue') },
      { path: '/server/:profileId/playlist/:id', name: 'server-playlist', meta: { section: 'library' }, component: () => import('./views/server/ServerCollectionView.vue'), props: { isPlaylist: true } },
      { path: '/server/:profileId/artist/:id', name: 'server-artist', meta: { section: 'library' }, component: () => import('./views/server/ServerArtistView.vue') },
      { path: '/library/favorite/:id', name: 'favorite-playlist', meta: { section: 'library' }, component: () => import('./views/FavoritePlaylistView.vue') },
      { path: '/mod/:modId/page/:page', name: 'mod-page', meta: { section: 'explore' }, component: () => import('./views/mods/ModPageView.vue') },
      { path: '/mod/:modId/:kind(playlist|album|artist|section)/:id', name: 'mod-collection', meta: { section: 'explore' }, component: () => import('./views/mods/ModCollectionView.vue') },
      { path: '/debug', name: 'debug', meta: { section: 'debug' }, component: () => import('./views/DebugView.vue') },
    ],
  })

  // 未捕获异常与未处理 rejection 全部进统一日志（含后端环形缓冲），
  // 崩溃收集才有前端现场可看
  const crashLog = createLogger('frontend-crash')
  window.addEventListener('error', (event) => {
    // ResizeObserver 回调内改动被观察元素尺寸时，浏览器必然报一次
    // "loop completed with undelivered notifications"（规范行为，下一帧自愈，
    // 无实际危害）。歌词字号是视口相对值，窗口/面板尺寸变化时极易触发，
    // 误报成崩溃只会污染日志，此处过滤
    if (event.message === 'ResizeObserver loop completed with undelivered notifications.') return
    crashLog.error('uncaught error:', event.message, event.filename, `${event.lineno}:${event.colno}`)
  })
  window.addEventListener('unhandledrejection', (event) => {
    crashLog.error('unhandled rejection:', event.reason instanceof Error ? `${event.reason.message}\n${event.reason.stack ?? ''}` : String(event.reason))
  })

  // 播放队列、历史与歌词偏移在 store 创建前取回，恢复仍是同步的，不会与首个操作竞争
  if (await userData) {
    removeLegacyCacheBuckets()
    await adoptPageReload()
  }

  const app = createApp(App)
  const reloadPage = createPageReloader({ isBusy: hasPageWork, log: message => crashLog.error(message) })
  installBrokenPageRecovery(app, { reloadPage, log: message => crashLog.error(message) })
  const pinia = createPinia()
  app.use(pinia)
  app.use(router)
  app.use(i18n)
  const settings = useSettingsStore(pinia)
  await settings.hydrate()
  const previousRoute = preloadedUserData()?.trayRestore?.snapshot.route
  if (previousRoute) await restoreRoute(router, previousRoute)
  app.onUnmount(await installUiScale(settings))
  app.mount('#app')
  installClipboardPasteGuard()
  installHostBackgroundSync()
  installMacTrafficLightAlignment()
  installRangeFill()
  if (isTauri()) {
    installRenderRecovery({
      recover: () => invoke('recover_page_rendering'),
      reloadPage,
      warn: message => createLogger('window').warn(message),
    })
  }
}

// 从这里开始出错由 bootMainWindow 处理，不再归 theme-init.js 管
document.documentElement.setAttribute('data-boot', 'started')
void mountWindow()
