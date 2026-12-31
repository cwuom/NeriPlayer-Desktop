// 主窗口侧的托盘桥：把曲目、文案、主题色发布给托盘（原生菜单 / Windows 自绘面板），
// 并执行托盘发回的动作。播放/暂停状态由后端 ticker 直接同步给托盘，这里不发
import { ref, watch } from 'vue'
import { invoke, isTauri } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import i18n from '@/i18n'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useLyricOffsetStore } from '@/stores/lyricOffset'
import { isMacPlatform } from '@/modules/shortcuts/platform'
import type { ShortcutActionId } from '@/modules/shortcuts/bindings'
import { activeLineIndex } from '@/modules/desktopLyrics/timeline'
import {
  closeDesktopLyricsWindow,
  desktopLyricsOpen,
  openDesktopLyricsWindow,
} from '@/modules/desktopLyrics/bridge'
import { getTrackCoverUrl } from '@/utils/trackCover'
import { buildBiliThumbnailUrl, coverImageUrl, normalizeProxiedCoverUrl, peekCoverImage, resolveCoverImage } from '@/utils/bilibiliCover'
import type { TrackInfo } from '@/types/track'
import { pollPlayback } from '@/modules/desktopLyrics/playbackPoll'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const log = createLogger('tray')

/** 面板用到的主题令牌；读的是 html 上的实色（自定义背景图只把 #app 内的 surface 换成半透明） */
export const TRAY_THEME_VARS = [
  '--md-primary',
  '--md-on-primary',
  '--md-primary-container',
  '--md-on-primary-container',
  '--md-secondary-container',
  '--md-on-secondary-container',
  '--md-surface-container',
  '--md-surface-container-high',
  '--md-surface-container-highest',
  '--md-on-surface',
  '--md-on-surface-variant',
  '--md-outline-variant',
] as const

const MENU_TEXT_KEYS = ['previous', 'play', 'pause', 'next', 'show_main', 'desktop_lyrics', 'menu_bar_lyrics', 'quit', 'idle'] as const
const PUBLISH_DEBOUNCE_MS = 120
const MENU_BAR_LYRIC_POLL_MS = 200
const MENU_BAR_LYRIC_MAX_CHARS = 24
// data URL 是 ASCII 字符串，长度上限与托盘后端的 MAX_COVER_URL_BYTES 一致
const MAX_TRAY_COVER_URL_CHARS = 1_000_000

export interface TrayBridgeOptions {
  openNowPlaying: () => void
  onShow: () => void
  /** 页面释放期间按下、由原生端补发的全局快捷键；pressedAt 为按下时的 Unix 毫秒 */
  onShortcut: (action: ShortcutActionId, pressedAt: number) => void
  /** 托盘「退出」：先落盘再结束进程 */
  quit: () => Promise<void>
}

function readTheme() {
  const root = document.documentElement
  const style = getComputedStyle(root)
  const vars: Record<string, string> = {}
  for (const name of TRAY_THEME_VARS) {
    const value = style.getPropertyValue(name).trim()
    if (value) vars[name] = value
  }
  return { dark: root.classList.contains('dark-theme'), vars }
}

function currentLocale(): string {
  return (i18n.global.locale as unknown as { value: string }).value
}

/** 托盘里只有 52px 见方，不为它去下原图 */
function trayCover(track: TrackInfo | null): string {
  return buildBiliThumbnailUrl(getTrackCoverUrl(track, 'list'), 156, 156)
}

function displayCover(raw: string, resolved = peekCoverImage(raw)): string {
  if (!raw) return ''
  return resolved && resolved.length <= MAX_TRAY_COVER_URL_CHARS ? resolved : coverImageUrl(raw)
}

export function installTrayBridge(options: TrayBridgeOptions): () => void {
  if (!isTauri()) return () => {}
  const player = usePlayerStore()
  const settings = useSettingsStore()
  const lyrics = isMacPlatform ? useCurrentLyricsStore() : null
  const offsets = isMacPlatform ? useLyricOffsetStore() : null
  let disposed = false
  let timer: ReturnType<typeof setTimeout> | null = null
  let lastSent = ''
  let releases: UnlistenFn[] = []
  const coverUrl = ref('')
  const menuBarLyric = ref('')
  let stopLyricPoll: (() => void) | null = null
  let releaseLyrics: (() => void) | null = null

  function updateMenuBarLyric() {
    if (!lyrics || !offsets || !settings.showMenuBarLyrics || !player.hasPlaybackSession) {
      menuBarLyric.value = ''
      return
    }
    const position = player.livePositionMs() + offsets.effectiveOffsetMs(player.currentTrack)
    const index = activeLineIndex(lyrics.lines, position)
    const text = lyrics.lines[index]?.text?.trim() || player.currentTrack?.title || ''
    const characters = Array.from(text.replace(/\p{Cc}/gu, ' ').replace(/\s+/g, ' ').trim())
    menuBarLyric.value = characters.length > MENU_BAR_LYRIC_MAX_CHARS
      ? characters.slice(0, MENU_BAR_LYRIC_MAX_CHARS).join('') + '…'
      : characters.join('')
  }

  const stopLyricWatch = watch(
    () => isMacPlatform && settings.showMenuBarLyrics && player.hasPlaybackSession,
    enabled => {
      stopLyricPoll?.()
      stopLyricPoll = null
      releaseLyrics?.()
      releaseLyrics = null
      if (enabled && lyrics) {
        releaseLyrics = lyrics.acquire()
        // 主窗口隐藏后 rAF 会停，菜单栏仍按播放时钟换行
        stopLyricPoll = pollPlayback({
          isPlaying: () => player.isPlaying,
          changes: () => [
            offsets?.effectiveOffsetMs(player.currentTrack),
            player.isPlaying ? null : player.interpolatedPositionMs,
          ],
          intervalMs: MENU_BAR_LYRIC_POLL_MS,
          run: updateMenuBarLyric,
        })
      }
      updateMenuBarLyric()
    },
    { immediate: true },
  )
  const stopLyricContentWatch = watch(
    () => [player.currentTrack, lyrics?.lines],
    updateMenuBarLyric,
  )

  function snapshot() {
    const texts: Record<string, string> = {}
    for (const key of MENU_TEXT_KEYS) texts[key] = i18n.global.t(`tray.${key}`)
    const current = player.currentTrack
    const track = player.hasPlaybackSession ? current : null
    return {
      locale: currentLocale(),
      texts,
      track: track
        ? { title: track.title || '', artist: track.artist || '', coverUrl: coverUrl.value }
        : null,
      // 窗口标题跟随当前曲目：加载途中暂停会清掉播放会话，但歌名应留在标题上
      currentTrack: current ? { title: current.title || '', artist: current.artist || '' } : null,
      theme: readTheme(),
      desktopLyricsOpen: desktopLyricsOpen.value,
      showMenuBarLyrics: isMacPlatform && settings.showMenuBarLyrics,
      menuBarLyric: menuBarLyric.value,
    }
  }

  function publishNow() {
    timer = null
    if (disposed) return
    const next = snapshot()
    const key = JSON.stringify(next)
    if (key === lastSent) return
    lastSent = key
    void invoke('publish_tray_snapshot', { snapshot: next }).catch(error => {
      lastSent = ''
      log.warn('tray snapshot not published:', summarizeLogError(error))
    })
  }

  function schedule() {
    if (disposed || timer) return
    timer = setTimeout(publishNow, PUBLISH_DEBOUNCE_MS)
  }

  // 缓存解析结果不会改变曲目的原始 URL，需要单独发布给托盘窗口
  const stopCoverWatch = watch(
    () => player.hasPlaybackSession ? trayCover(player.currentTrack) : '',
    (raw, _, onCleanup) => {
      let active = true
      onCleanup(() => { active = false })
      coverUrl.value = displayCover(raw)
      const proxiedUrl = normalizeProxiedCoverUrl(raw)
      if (!proxiedUrl || peekCoverImage(raw)) return
      void resolveCoverImage(proxiedUrl).then(resolved => {
        if (active && !disposed) coverUrl.value = displayCover(raw, resolved)
      }).catch(error => {
        if (active && !disposed) log.warn('tray cover not resolved:', summarizeLogError(error))
      })
    },
    { immediate: true },
  )

  const stopWatch = watch(
    () => [
      player.hasPlaybackSession,
      player.currentTrack?.id,
      player.currentTrack?.title,
      player.currentTrack?.artist,
      trayCover(player.currentTrack),
      coverUrl.value,
      currentLocale(),
      desktopLyricsOpen.value,
      settings.showMenuBarLyrics,
      menuBarLyric.value,
    ],
    schedule,
  )
  // 深浅色切换改 html 的 class，主题色与动态取色写在 html 的行内样式上
  const observer = new MutationObserver(schedule)
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ['class', 'style'] })

  void Promise.all([
    listen('tray:shown', () => options.onShow()),
    listen<{ action: ShortcutActionId; pressedAt: number }>(
      'tray:shortcut',
      ({ payload }) => options.onShortcut(payload.action, payload.pressedAt),
    ),
    listen('tray:open-now-playing', () => {
      if (player.hasPlaybackSession) options.openNowPlaying()
    }),
    listen('tray:toggle-desktop-lyrics', () => {
      const task = desktopLyricsOpen.value ? closeDesktopLyricsWindow() : openDesktopLyricsWindow()
      void task.catch(error => log.warn('desktop lyrics toggle failed:', summarizeLogError(error)))
    }),
    listen('tray:toggle-menu-bar-lyrics', () => {
      if (isMacPlatform) settings.showMenuBarLyrics = !settings.showMenuBarLyrics
    }),
    listen('tray:quit', () => {
      void options.quit().catch(error => {
        log.warn('quit failed:', summarizeLogError(error))
      })
    }),
  ]).then(list => {
    if (disposed) list.forEach(release => release())
    else releases = list
  }).catch(error => log.warn('tray listeners unavailable:', summarizeLogError(error)))

  publishNow()

  return () => {
    disposed = true
    if (timer) clearTimeout(timer)
    timer = null
    stopWatch()
    stopCoverWatch()
    stopLyricWatch()
    stopLyricContentWatch()
    stopLyricPoll?.()
    releaseLyrics?.()
    observer.disconnect()
    releases.forEach(release => release())
    releases = []
  }
}
