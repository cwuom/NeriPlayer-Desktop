import { defineStore } from 'pinia'
import { ref, shallowRef, watch, type Ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { createLogger } from '@/utils/logger'
import { DEFAULT_APP_ICON, normalizeAppIcon, type AppIcon } from '@/modules/settings/appIcon'
import { normalizeDesktopLyricsStyle, sanitizeFontFamily, type DesktopLyricsStyle } from '@/modules/desktopLyrics/style'
import { normalizeShortcutBindings, type ShortcutBindings } from '@/modules/shortcuts/bindings'
import { migrateLegacyAudioEffects, normalizeAudioEffectsSettings, type AudioEffectsSettings } from '@/modules/audioEffects/model'
import { DEFAULT_LYRIC_SOURCES, type DefaultLyricSource } from '@/modules/lyrics/lyricSourcePreference'
import { DEFAULT_LYRICS_API_PORT, normalizeLyricsApiPort } from '@/modules/lyricsApi/port'
import { normalizeKaraokeSettings, type KaraokeSettings } from '@/modules/neural/karaoke'
import { normalizeUiScale, UI_SCALE_DEFAULT, UI_SCALE_MAX, UI_SCALE_MIN, UI_SCALE_STEP } from '@/modules/settings/uiScaleRange'
import { normalizeTextScale, TEXT_SCALE_DEFAULT } from '@/modules/settings/textScale'
import { BACKGROUND_TINT_DEFAULT, BACKGROUND_TINT_STRENGTH_DEFAULT, clampTintStrength, normalizeBackgroundTint } from '@/utils/theme/cleanScheme'
import { normalizeInsightSource, type InsightSource } from '@/modules/insight/musicMood'
import { normalizeLibraryTabOrder, type LibraryTabKey } from '@/modules/library/libraryTabOrder'
import { defaultHomeLayout, normalizeHomeLayout, type HomeLayout } from '@/modules/home/homeLayout'
import { localeOfSystem } from '@/i18n/systemLocale'

const log = createLogger('settings')

// 取值域已下沉到 modules，这里继续导出以兼容现有调用方
export { DEFAULT_LYRIC_SOURCES, normalizeUiScale, UI_SCALE_DEFAULT, UI_SCALE_MAX, UI_SCALE_MIN, UI_SCALE_STEP }
export type { DefaultLyricSource }

export type ThemeMode = 'system' | 'dark' | 'light'
export type CoverStyle = 'disc' | 'card'
export type ColorMode = 'system' | 'default' | 'cover'
export type LocalLibrarySortBy = 'default' | 'modified' | 'title' | 'artist' | 'album' | 'duration'

export const YOUTUBE_PLAYBACK_SOURCES = [
  'automatic', 'visionos', 'android_vr', 'web_remix', 'tv_html5', 'web_creator',
] as const
export type YouTubePlaybackSource = typeof YOUTUBE_PLAYBACK_SOURCES[number]

export interface AppSettings {
  formatVersion: number
  darkMode: ThemeMode
  themeColor: string
  uiScale: number
  /** 只缩放文字的百分比（85–150），与 uiScale 的整体缩放独立 */
  textScale: number
  /** 背景偏色来源：accent 跟随强调色 / neutral 纯中性 / #rrggbb 指定颜色 */
  backgroundTint: string
  /** 背景偏色强度 0–100 */
  backgroundTintStrength: number
  appIcon: AppIcon
  appFontFamily: string
  lyricFontFamily: string
  locale: string
  defaultScreen: string
  /** 媒体库顶部标签的自定义顺序，空数组表示跟随默认顺序（对齐 Android library_tab_order） */
  libraryTabOrder: LibraryTabKey[]
  /** 首页栏目的顺序与隐藏（对齐 Android home_*_order / home_*_hidden） */
  homeLayout: HomeLayout
  /** 关闭主窗口时收进托盘继续播放；关掉后关闭即退出 */
  closeToTray: boolean
  lightweightMode: boolean
  /** 开机自启拉起时不弹出主窗口，留在托盘；手动打开照常显示 */
  autostartToTray: boolean
  showMenuBarLyrics: boolean
  /** 允许其他软件经本机接口读取当前歌词 */
  localLyricsApiEnabled: boolean
  localLyricsApiPort: number
  showCoverBadge: boolean
  showNowPlayingTitle: boolean
  showToolbarDock: boolean
  showQualitySwitch: boolean
  showAudioCodec: boolean
  showAudioSpec: boolean
  showAudioBitrate: boolean
  showAudioFormat: boolean
  showAudioChannels: boolean
  showAudioSampleRate: boolean
  showAudioBitDepth: boolean
  lyricFontScale: number
  lyricTranslationScale: number
  crossfade: boolean
  normalizeVolume: boolean
  /** 多声道（AC-3/E-AC-3）音轨保留码流自带的动态范围压缩 */
  multichannelDrc: boolean
  volumeBalance: number
  fadeIn: boolean
  fadeInDuration: number
  fadeOutDuration: number
  crossfadeNext: boolean
  crossfadeInDuration: number
  crossfadeOutDuration: number
  keepProgress: boolean
  rememberLongFormProgress: boolean
  /** 音乐情绪识别（Android track_mood_enabled）；关闭后不再识别，已有结论保留 */
  trackMoodEnabled: boolean
  /** 情绪以谁为准（Android track_insight_source）：平台标签加本地分析，或只用本地分析 */
  trackInsightSource: InsightSource
  /** 查询 BilibiliSponsorBlock 社区片段并自动跳过（Android bili_sponsor_block_enabled），会把 BV 号哈希前缀发给第三方，默认关 */
  biliSponsorBlockEnabled: boolean
  keepPlaybackMode: boolean
  /** 播放超过 3 秒时「上一首」先回到本曲开头；关掉后总是直接切到上一首 */
  prevRestartsTrack: boolean
  /** 播放时跳过「不喜欢」名单里的歌；心动模式总是按名单来，不看这里 */
  dislikeListInPlaybackEnabled: boolean
  doubleClickPlay: boolean
  localLibrarySortBy: LocalLibrarySortBy
  localLibrarySortDescending: boolean
  showTranslation: boolean
  showRomanization: boolean
  lyricBlur: boolean
  lyricBlurAmount: number
  lyricEmphasisThresholdMs: number
  cloudMusicOffset: number
  qqMusicOffset: number
  kugouOffset: number
  lrclibOffset: number
  amllTtmlOffset: number
  biliCcSubtitleOffset: number
  biliCcSubtitleEnabled: boolean
  biliCcSubtitleLanguage: string
  biliCcSubtitleAiFallback: boolean
  coverStyle: CoverStyle
  advancedLyrics: boolean
  /** 有逐字结果时优先用；关闭后不再用 AMLL/酷狗补逐字（Android prefer_word_timed_lyrics） */
  preferWordTimedLyrics: boolean
  /** 播放时在本机听歌，给只有整行时间的歌词补上逐字时间（Android lyric_word_alignment）；要先下载模型 */
  lyricWordAlignmentEnabled: boolean
  /** 播放时优先尝试的歌词源，找不到时回退自动（Android default_lyric_source） */
  defaultLyricSource: DefaultLyricSource
  dynamicBackground: boolean
  colorMode: ColorMode
  audioReactive: boolean
  /** Caps the frame rate and pauses background animation while a full-screen overlay is
   * open (off by default: visuals come first) */
  lowPerformanceMode: boolean
  coverBlurBg: boolean
  coverBlurAmount: number
  coverBlurDarken: number
  neteaseQuality: string
  qqMusicQuality: string
  youtubeQuality: string
  biliQuality: string
  youtubePlaybackSource: YouTubePlaybackSource
  /** YouTube 内容语言，空串为按界面语言推导（Android youtube_content_language），取值由后端按白名单规整 */
  youtubeContentLanguage: string
  /** YouTube 内容地区，空串为按界面语言推导（Android youtube_content_country） */
  youtubeContentCountry: string
  /** 目录里隐藏露骨内容（Android youtube_hide_explicit） */
  youtubeHideExplicit: boolean
  /** 目录里隐藏 MV（Android youtube_hide_music_videos） */
  youtubeHideMusicVideos: boolean
  neteaseAutoSourceSwitch: boolean
  neteaseLocalSourceFallback: boolean
  /** 收听计入网易云听歌记录（Android netease_play_history_sync_enabled），会把收听发给平台，默认关 */
  neteasePlayHistorySyncEnabled: boolean
  /** 播放进度计入 B 站观看历史（Android bili_play_history_sync_enabled），默认关 */
  biliPlayHistorySyncEnabled: boolean
  /** 听歌记录同步到自建音乐服务器 */
  serverPlayHistorySyncEnabled: boolean
  bypassProxy: boolean
  /** 自定义代理 `http://host:port` / `socks5://host:port`，空串为关闭（Android network_proxy_endpoint） */
  networkProxyEndpoint: string
  /** DNS over HTTPS 地址，空串为系统 DNS（Android network_doh_endpoint） */
  networkDohEndpoint: string
  internationalizationEnabled: boolean
  exploreSearchHistoryEnabled: boolean
  backgroundImageUri: string
  backgroundImageBlur: number
  backgroundImageAlpha: number
  /** 背景图压暗程度 0–0.8：亮色图片上文字看不清时调暗 */
  backgroundImageDim: number
  /** 背景图模式下卡片、搜索框等控件的实时玻璃模糊（Android enhanced_advanced_blur_enabled） */
  enhancedAdvancedBlur: boolean
  /** 玻璃模糊半径（px），12–64 按 4 对齐（Android enhanced_advanced_blur_radius_dp） */
  enhancedAdvancedBlurRadius: number
  devModeEnabled: boolean
  logToFile: boolean
  logLevel: string
  maxCacheSize: number
  downloadNameTemplate: string
  downloadDir: string
  /** 音频与封面缓存的自定义目录，空串为默认缓存目录；只能经 set_media_cache_dir 修改 */
  mediaCacheDir: string
  downloadParallelism: number
  downloadAutoFillMetadata: boolean
  downloadEmbedLyrics: boolean
  downloadFollowPlaybackQuality: boolean
  downloadNeteaseQuality: string
  downloadQqMusicQuality: string
  downloadYoutubeQuality: string
  downloadBiliQuality: string
  ltServerUrl: string
  ltNickname: string
  ltAllowMemberControl: boolean
  ltAutoPauseOnMemberChange: boolean
  ltShareAudioLinks: boolean
  volume: number
  audioOutputDevice: string
  /** Windows WASAPI 独占输出；其它平台不显示、不生效 */
  audioExclusiveMode: boolean
  playbackSpeed: number
  playbackPitch: number
  vinylEffectEnabled: boolean
  audioEffects: AudioEffectsSettings
  loudnessGainMb: number
  equalizerEnabled: boolean
  equalizerPresetId: string
  equalizerBands: number[]
  desktopLyrics: DesktopLyricsStyle
  /** 卡拉 OK 的两路响度、模型和性能模式；开关只在本次运行有效，不在这里 */
  karaoke: KaraokeSettings
  /** 快捷键改键，只存与默认不同的项 */
  shortcutBindings: ShortcutBindings
  /** 系统级全局快捷键总开关 */
  globalShortcutsEnabled: boolean
}

interface SettingsLoadResult {
  settings: AppSettings
  persisted: boolean
}

type SettingKey = Exclude<keyof AppSettings, 'formatVersion'>
type SettingRefs = { [K in SettingKey]: Ref<AppSettings[K]> }

const SETTINGS_FORMAT_VERSION = 1
const LEGACY_PREFIX = 'neri:'
export const DEFAULT_DOWNLOAD_NAME_TEMPLATE = '%title% - %artist% - %album% - %source%'
export const MIN_DOWNLOAD_PARALLELISM = 1
export const MAX_DOWNLOAD_PARALLELISM = 8
export const DEFAULT_DOWNLOAD_PARALLELISM = 6
export const MIN_MEDIA_CACHE_SIZE_MB = 256
export const MAX_MEDIA_CACHE_SIZE_MB = 512 * 1024
// 对齐 Android LyricFontScale 0.5–1.6
export const LYRIC_FONT_SCALE_MIN = 0.5
export const LYRIC_FONT_SCALE_MAX = 1.6
export const LYRIC_FONT_SCALE_STEP = 0.05
export const LYRIC_TRANSLATION_SCALE_DEFAULT = 1
export const LYRIC_TRANSLATION_SCALE_MIN = 0.5
export const LYRIC_TRANSLATION_SCALE_MAX = 2
export const LYRIC_TRANSLATION_SCALE_STEP = 0.05
// 封面模糊强度 × 30 = CSS 模糊半径（px），8 档上限即 240px
export const COVER_BLUR_PX_PER_UNIT = 30
export const MAX_COVER_BLUR_AMOUNT = 8
// 对齐 Android EnhancedAdvancedBlurPreference 12–64dp，按 4 对齐
export const ENHANCED_BLUR_RADIUS_MIN = 12
export const ENHANCED_BLUR_RADIUS_MAX = 64
export const ENHANCED_BLUR_RADIUS_STEP = 4
// 对齐 Android LyricDefaultOffset ±5000ms，按 50ms 对齐
export const LYRIC_DEFAULT_OFFSET_RANGE_MS = 5000
export const LYRIC_DEFAULT_OFFSET_STEP_MS = 50
export const LYRIC_EMPHASIS_THRESHOLD_DEFAULT_MS = 700
export const LYRIC_EMPHASIS_THRESHOLD_MIN_MS = 300
export const LYRIC_EMPHASIS_THRESHOLD_MAX_MS = 2000
export const LYRIC_EMPHASIS_THRESHOLD_STEP_MS = 50
const NETEASE_QUALITIES = ['standard', 'higher', 'exhigh', 'lossless', 'hires', 'jyeffect', 'sky', 'jymaster']
const QQ_QUALITIES = ['standard', 'high', 'lossless']
const YOUTUBE_QUALITIES = ['low', 'medium', 'high', 'very_high']
const BILI_QUALITIES = ['low', 'medium', 'high', 'dolby', 'lossless', 'hires']

const DEFAULT_SETTINGS: AppSettings = {
  formatVersion: SETTINGS_FORMAT_VERSION,
  darkMode: 'dark',
  themeColor: 'purple',
  uiScale: UI_SCALE_DEFAULT,
  textScale: TEXT_SCALE_DEFAULT,
  backgroundTint: BACKGROUND_TINT_DEFAULT,
  backgroundTintStrength: BACKGROUND_TINT_STRENGTH_DEFAULT,
  appIcon: DEFAULT_APP_ICON,
  appFontFamily: '',
  lyricFontFamily: '',
  locale: detectLocale(),
  defaultScreen: 'home',
  libraryTabOrder: [],
  homeLayout: defaultHomeLayout(),
  closeToTray: true,
  lightweightMode: false,
  autostartToTray: true,
  showCoverBadge: true,
  showNowPlayingTitle: true,
  showToolbarDock: true,
  showQualitySwitch: false,
  showAudioCodec: true,
  showAudioSpec: true,
  showAudioBitrate: true,
  showAudioFormat: true,
  showAudioChannels: false,
  showAudioSampleRate: false,
  showAudioBitDepth: false,
  lyricFontScale: 1,
  lyricTranslationScale: LYRIC_TRANSLATION_SCALE_DEFAULT,
  crossfade: false,
  normalizeVolume: false,
  multichannelDrc: false,
  volumeBalance: 0,
  fadeIn: false,
  fadeInDuration: 500,
  fadeOutDuration: 500,
  crossfadeNext: false,
  crossfadeInDuration: 500,
  crossfadeOutDuration: 500,
  keepProgress: true,
  rememberLongFormProgress: true,
  trackMoodEnabled: true,
  trackInsightSource: 'netease',
  biliSponsorBlockEnabled: false,
  keepPlaybackMode: true,
  prevRestartsTrack: true,
  dislikeListInPlaybackEnabled: true,
  doubleClickPlay: false,
  localLibrarySortBy: 'default',
  localLibrarySortDescending: false,
  showTranslation: true,
  showRomanization: false,
  lyricBlur: true,
  lyricBlurAmount: 1.5,
  lyricEmphasisThresholdMs: LYRIC_EMPHASIS_THRESHOLD_DEFAULT_MS,
  cloudMusicOffset: 1000,
  qqMusicOffset: 500,
  kugouOffset: 0,
  lrclibOffset: 0,
  amllTtmlOffset: 0,
  biliCcSubtitleOffset: 0,
  biliCcSubtitleEnabled: true,
  biliCcSubtitleLanguage: '',
  biliCcSubtitleAiFallback: true,
  coverStyle: 'card',
  advancedLyrics: true,
  preferWordTimedLyrics: true,
  lyricWordAlignmentEnabled: false,
  defaultLyricSource: 'automatic',
  dynamicBackground: true,
  colorMode: 'cover',
  audioReactive: true,
  lowPerformanceMode: false,
  coverBlurBg: false,
  coverBlurAmount: 1.5,
  coverBlurDarken: 0.2,
  neteaseQuality: 'exhigh',
  qqMusicQuality: 'high',
  youtubeQuality: 'very_high',
  biliQuality: 'high',
  youtubePlaybackSource: 'automatic',
  youtubeContentLanguage: '',
  youtubeContentCountry: '',
  youtubeHideExplicit: false,
  youtubeHideMusicVideos: false,
  neteaseAutoSourceSwitch: false,
  neteaseLocalSourceFallback: false,
  neteasePlayHistorySyncEnabled: false,
  biliPlayHistorySyncEnabled: false,
  serverPlayHistorySyncEnabled: false,
  bypassProxy: true,
  networkProxyEndpoint: '',
  networkDohEndpoint: '',
  internationalizationEnabled: false,
  exploreSearchHistoryEnabled: true,
  backgroundImageUri: '',
  backgroundImageBlur: 20,
  backgroundImageAlpha: 0.3,
  backgroundImageDim: 0,
  enhancedAdvancedBlur: true,
  enhancedAdvancedBlurRadius: 36,
  devModeEnabled: false,
  logToFile: false,
  logLevel: 'info',
  maxCacheSize: 1024,
  downloadNameTemplate: DEFAULT_DOWNLOAD_NAME_TEMPLATE,
  downloadDir: '',
  mediaCacheDir: '',
  downloadParallelism: DEFAULT_DOWNLOAD_PARALLELISM,
  downloadAutoFillMetadata: true,
  downloadEmbedLyrics: false,
  downloadFollowPlaybackQuality: true,
  downloadNeteaseQuality: 'exhigh',
  downloadQqMusicQuality: 'high',
  downloadYoutubeQuality: 'high',
  downloadBiliQuality: 'high',
  ltServerUrl: 'https://neriplayer.hancat.work',
  ltNickname: '',
  ltAllowMemberControl: true,
  ltAutoPauseOnMemberChange: true,
  ltShareAudioLinks: true,
  volume: 1,
  audioOutputDevice: '',
  audioExclusiveMode: false,
  playbackSpeed: 1,
  playbackPitch: 1,
  vinylEffectEnabled: false,
  audioEffects: normalizeAudioEffectsSettings(undefined),
  loudnessGainMb: 0,
  equalizerEnabled: false,
  equalizerPresetId: 'flat',
  equalizerBands: [0, 0, 0, 0, 0],
  desktopLyrics: normalizeDesktopLyricsStyle(null),
  karaoke: normalizeKaraokeSettings(null),
  showMenuBarLyrics: false,
  localLyricsApiEnabled: false,
  localLyricsApiPort: DEFAULT_LYRICS_API_PORT,
  shortcutBindings: { local: {}, global: {} },
  globalShortcutsEnabled: false,
}

const LEGACY_KEYS: Partial<Record<SettingKey, string>> = {
  darkMode: 'dark_mode',
  themeColor: 'theme_color',
  uiScale: 'ui_scale',
  appIcon: 'app_icon',
  appFontFamily: 'app_font_family',
  lyricFontFamily: 'lyric_font_family',
  defaultScreen: 'default_screen',
  libraryTabOrder: 'library_tab_order',
  homeLayout: 'home_layout',
  showCoverBadge: 'cover_badge',
  showNowPlayingTitle: 'np_title',
  showToolbarDock: 'np_toolbar',
  showQualitySwitch: 'quality_switch',
  showAudioCodec: 'audio_codec',
  showAudioSpec: 'audio_spec',
  showAudioBitrate: 'audio_bitrate',
  showAudioFormat: 'audio_format',
  showAudioChannels: 'audio_channels',
  showAudioSampleRate: 'audio_sample_rate',
  showAudioBitDepth: 'audio_bit_depth',
  lyricFontScale: 'lyric_font_scale',
  lyricTranslationScale: 'lyric_translation_scale',
  crossfade: 'crossfade',
  normalizeVolume: 'normalize',
  fadeIn: 'fade_in',
  fadeInDuration: 'fade_in_duration',
  fadeOutDuration: 'fade_out_duration',
  crossfadeNext: 'crossfade_next',
  crossfadeInDuration: 'crossfade_in_duration',
  crossfadeOutDuration: 'crossfade_out_duration',
  keepProgress: 'keep_progress',
  keepPlaybackMode: 'keep_mode',
  doubleClickPlay: 'double_click_play',
  localLibrarySortBy: 'local_library_sort_by',
  localLibrarySortDescending: 'local_library_sort_descending',
  showTranslation: 'show_translation',
  lyricBlur: 'lyric_blur',
  lyricBlurAmount: 'lyric_blur_amount',
  lyricEmphasisThresholdMs: 'lyric_emphasis_threshold_ms',
  desktopLyrics: 'desktop_lyrics',
  cloudMusicOffset: 'cloud_offset',
  qqMusicOffset: 'qq_offset',
  coverStyle: 'cover_style',
  advancedLyrics: 'advanced_lyrics',
  dynamicBackground: 'dynamic_bg',
  audioReactive: 'audio_reactive',
  lowPerformanceMode: 'low_performance_mode',
  coverBlurBg: 'cover_blur_bg',
  coverBlurAmount: 'cover_blur_amount',
  coverBlurDarken: 'cover_blur_darken',
  neteaseQuality: 'netease_quality',
  qqMusicQuality: 'qq_quality',
  youtubeQuality: 'youtube_quality',
  biliQuality: 'bili_quality',
  youtubePlaybackSource: 'youtube_playback_source',
  neteaseAutoSourceSwitch: 'netease_auto_source_switch',
  neteaseLocalSourceFallback: 'netease_local_source_fallback',
  bypassProxy: 'bypass_proxy',
  internationalizationEnabled: 'intl_enabled',
  backgroundImageUri: 'bg_image_uri',
  backgroundImageBlur: 'bg_image_blur',
  backgroundImageAlpha: 'bg_image_alpha',
  devModeEnabled: 'dev_mode',
  logToFile: 'log_to_file',
  logLevel: 'log_level',
  maxCacheSize: 'cache_size',
  downloadNameTemplate: 'download_template',
  downloadDir: 'download_dir',
  downloadParallelism: 'download_parallelism',
  downloadAutoFillMetadata: 'download_auto_fill_metadata',
  downloadEmbedLyrics: 'download_embed_lyrics',
  downloadFollowPlaybackQuality: 'download_follow_playback_quality',
  downloadNeteaseQuality: 'download_netease_quality',
  downloadQqMusicQuality: 'download_qq_quality',
  downloadYoutubeQuality: 'download_youtube_quality',
  downloadBiliQuality: 'download_bili_quality',
  ltServerUrl: 'lt_server_url',
  ltNickname: 'lt_nickname',
  ltAllowMemberControl: 'lt_allow_member_control',
  ltAutoPauseOnMemberChange: 'lt_auto_pause_on_change',
  ltShareAudioLinks: 'lt_share_audio_links',
  playbackSpeed: 'playback_speed',
  playbackPitch: 'playback_pitch',
  vinylEffectEnabled: 'vinyl_effect_enabled',
  audioEffects: 'audio_effects',
  loudnessGainMb: 'loudness_gain_mb',
  equalizerEnabled: 'equalizer_enabled',
  equalizerPresetId: 'equalizer_preset_id',
  equalizerBands: 'equalizer_bands',
}

function detectLocale(): string {
  if (typeof localStorage !== 'undefined') {
    const stored = localStorage.getItem('locale')
    if (stored && ['zh-CN', 'zh-TW', 'en', 'ja'].includes(stored)) return stored
  }
  return localeOfSystem(typeof navigator !== 'undefined' ? navigator.language : 'zh-CN')
}

function parseLegacyValue(key: string): unknown {
  if (typeof localStorage === 'undefined') return undefined
  try {
    const raw = localStorage.getItem(`${LEGACY_PREFIX}${key}`)
    return raw === null ? undefined : JSON.parse(raw)
  } catch {
    return undefined
  }
}

function readLegacySnapshot(): Partial<AppSettings> {
  const result: Partial<AppSettings> = {}
  for (const [settingKey, legacyKey] of Object.entries(LEGACY_KEYS)) {
    const value = parseLegacyValue(legacyKey)
    if (value !== undefined) {
      ;(result as Record<string, unknown>)[settingKey] = value
    }
  }

  if (typeof localStorage !== 'undefined') {
    const themeMode = localStorage.getItem('theme-mode')
    const themeColor = localStorage.getItem('theme-color')
    const locale = localStorage.getItem('locale')
    if (themeMode) result.darkMode = themeMode as ThemeMode
    if (themeColor) result.themeColor = themeColor
    if (locale) result.locale = locale

    try {
      const playerState = JSON.parse(localStorage.getItem('neri:player-state') || '{}')
      if (typeof playerState.volume === 'number') result.volume = playerState.volume
    } catch {
      // 旧播放器快照损坏时继续使用默认设置
    }
  }
  return result
}

function hasLegacySnapshot(): boolean {
  if (typeof localStorage === 'undefined') return false
  return Object.values(LEGACY_KEYS).some(key => localStorage.getItem(`${LEGACY_PREFIX}${key}`) !== null)
    || localStorage.getItem('theme-mode') !== null
    || localStorage.getItem('theme-color') !== null
    || localStorage.getItem('locale') !== null
    || localStorage.getItem('neri:player-state') !== null
}

/** Restore settings over current defaults and normalize persisted values before use or export. */
function normalizeSnapshot(input: unknown): AppSettings {
  const source = input && typeof input === 'object' ? input as Partial<AppSettings> : {}
  const result = { ...DEFAULT_SETTINGS, equalizerBands: [...DEFAULT_SETTINGS.equalizerBands] }

  for (const key of Object.keys(DEFAULT_SETTINGS) as Array<keyof AppSettings>) {
    if (key === 'formatVersion' || !(key in source)) continue
    const value = source[key]
    const defaultValue = DEFAULT_SETTINGS[key]
    if (Array.isArray(defaultValue)) {
      if (Array.isArray(value) && value.every(item => typeof item === 'number')) {
        ;(result as Record<string, unknown>)[key] = [...value]
      }
    } else if (typeof value === typeof defaultValue) {
      ;(result as Record<string, unknown>)[key] = value
    }
  }

  for (const [key, legacyKey] of [
    ['showAudioFormat', 'showAudioCodec'],
    ['showAudioChannels', 'showAudioSpec'],
    ['showAudioSampleRate', 'showAudioSpec'],
    ['showAudioBitDepth', 'showAudioSpec'],
  ] as const) {
    if (!(key in source) && typeof source[legacyKey] === 'boolean') result[key] = source[legacyKey]
  }

  if (!['system', 'dark', 'light'].includes(result.darkMode)) result.darkMode = DEFAULT_SETTINGS.darkMode
  result.uiScale = normalizeUiScale(result.uiScale)
  result.textScale = normalizeTextScale(result.textScale)
  result.backgroundTint = normalizeBackgroundTint(result.backgroundTint)
  result.backgroundTintStrength = clampTintStrength(result.backgroundTintStrength)
  result.appIcon = normalizeAppIcon(result.appIcon)
  result.appFontFamily = sanitizeFontFamily(result.appFontFamily)
  result.lyricFontFamily = sanitizeFontFamily(result.lyricFontFamily)
  if (!['disc', 'card'].includes(result.coverStyle)) result.coverStyle = DEFAULT_SETTINGS.coverStyle
  // 旧版只有「封面动态取色」开关
  const legacyDynamicColor = (source as { dynamicColor?: unknown }).dynamicColor
  if (!('colorMode' in source) && legacyDynamicColor === true) result.colorMode = 'cover'
  if (!['system', 'default', 'cover'].includes(result.colorMode)) result.colorMode = DEFAULT_SETTINGS.colorMode
  if (!['home', 'explore', 'library'].includes(result.defaultScreen)) result.defaultScreen = DEFAULT_SETTINGS.defaultScreen
  // 上面的通用数组分支只收数字数组，这里单独规整；同时换掉与默认值共用的数组引用
  result.libraryTabOrder = normalizeLibraryTabOrder(source.libraryTabOrder)
  result.homeLayout = normalizeHomeLayout(source.homeLayout)
  if (!['default', 'modified', 'title', 'artist', 'album', 'duration'].includes(result.localLibrarySortBy)) result.localLibrarySortBy = DEFAULT_SETTINGS.localLibrarySortBy
  if (!['zh-CN', 'zh-TW', 'en', 'ja'].includes(result.locale)) result.locale = DEFAULT_SETTINGS.locale
  if (!['off', 'error', 'warn', 'info', 'debug', 'trace'].includes(result.logLevel)) result.logLevel = DEFAULT_SETTINGS.logLevel
  if (result.themeColor.startsWith('#')) result.themeColor = result.themeColor === '#6750A4' ? 'purple' : DEFAULT_SETTINGS.themeColor
  result.trackInsightSource = normalizeInsightSource(result.trackInsightSource)
  result.youtubePlaybackSource = normalizeYouTubePlaybackSource(result.youtubePlaybackSource)
  result.youtubeContentLanguage = result.youtubeContentLanguage.trim()
  result.youtubeContentCountry = result.youtubeContentCountry.trim()
  result.downloadParallelism = Number.isFinite(result.downloadParallelism)
    ? clamp(Math.round(result.downloadParallelism), MIN_DOWNLOAD_PARALLELISM, MAX_DOWNLOAD_PARALLELISM)
    : DEFAULT_DOWNLOAD_PARALLELISM
  result.downloadNameTemplate = result.downloadNameTemplate.trim() || DEFAULT_DOWNLOAD_NAME_TEMPLATE
  result.downloadDir = result.downloadDir.trim()
  result.mediaCacheDir = result.mediaCacheDir.trim()
  result.networkProxyEndpoint = result.networkProxyEndpoint.trim()
  result.networkDohEndpoint = result.networkDohEndpoint.trim()
  // 网易云「较高」的取值是 higher（与播放页、Android 一致）；旧版设置页写的是 high
  result.neteaseQuality = normalizeChoice(canonicalNeteaseQuality(result.neteaseQuality), NETEASE_QUALITIES, 'exhigh')
  result.qqMusicQuality = normalizeChoice(result.qqMusicQuality, QQ_QUALITIES, 'high')
  result.youtubeQuality = normalizeChoice(result.youtubeQuality, YOUTUBE_QUALITIES, 'very_high')
  result.biliQuality = normalizeChoice(result.biliQuality, BILI_QUALITIES, 'high')
  result.downloadNeteaseQuality = normalizeChoice(canonicalNeteaseQuality(result.downloadNeteaseQuality), NETEASE_QUALITIES, 'exhigh')
  result.downloadQqMusicQuality = normalizeChoice(result.downloadQqMusicQuality, QQ_QUALITIES, 'high')
  result.downloadYoutubeQuality = normalizeChoice(result.downloadYoutubeQuality, YOUTUBE_QUALITIES, 'high')
  result.downloadBiliQuality = normalizeChoice(result.downloadBiliQuality, BILI_QUALITIES, 'high')
  result.defaultLyricSource = normalizeChoice(result.defaultLyricSource, [...DEFAULT_LYRIC_SOURCES], 'automatic') as DefaultLyricSource

  // 旧版「无缝切换」与「切歌交叉淡入淡出」是同一效果的两个开关，合并到后者并沿用当时的淡入淡出时长
  if (result.crossfade) {
    if (!result.crossfadeNext) {
      result.crossfadeNext = true
      result.crossfadeInDuration = result.fadeInDuration
      result.crossfadeOutDuration = result.fadeOutDuration
    }
    result.crossfade = false
  }

  // 毫秒、MB 等字段在 Rust 端是整数，带小数会让整份设置保存失败
  result.lyricFontScale = clamp(result.lyricFontScale, LYRIC_FONT_SCALE_MIN, LYRIC_FONT_SCALE_MAX)
  result.lyricTranslationScale = Number.isFinite(result.lyricTranslationScale)
    ? clamp(result.lyricTranslationScale, LYRIC_TRANSLATION_SCALE_MIN, LYRIC_TRANSLATION_SCALE_MAX)
    : LYRIC_TRANSLATION_SCALE_DEFAULT
  result.fadeInDuration = clampInteger(result.fadeInDuration, 0, 10000)
  result.fadeOutDuration = clampInteger(result.fadeOutDuration, 0, 10000)
  result.crossfadeInDuration = clampInteger(result.crossfadeInDuration, 0, 10000)
  result.crossfadeOutDuration = clampInteger(result.crossfadeOutDuration, 0, 10000)
  result.lyricBlurAmount = clamp(result.lyricBlurAmount, 0, 8)
  result.lyricEmphasisThresholdMs = normalizeLyricEmphasisThresholdMs(result.lyricEmphasisThresholdMs)
  result.cloudMusicOffset = normalizeLyricDefaultOffset(result.cloudMusicOffset, DEFAULT_SETTINGS.cloudMusicOffset)
  result.qqMusicOffset = normalizeLyricDefaultOffset(result.qqMusicOffset, DEFAULT_SETTINGS.qqMusicOffset)
  result.kugouOffset = normalizeLyricDefaultOffset(result.kugouOffset, DEFAULT_SETTINGS.kugouOffset)
  result.lrclibOffset = normalizeLyricDefaultOffset(result.lrclibOffset, DEFAULT_SETTINGS.lrclibOffset)
  result.amllTtmlOffset = normalizeLyricDefaultOffset(result.amllTtmlOffset, DEFAULT_SETTINGS.amllTtmlOffset)
  result.biliCcSubtitleOffset = normalizeLyricDefaultOffset(result.biliCcSubtitleOffset, DEFAULT_SETTINGS.biliCcSubtitleOffset)
  result.biliCcSubtitleLanguage = /^[a-zA-Z0-9_-]{1,32}$/.test(result.biliCcSubtitleLanguage.trim()) ? result.biliCcSubtitleLanguage.trim() : ''
  result.coverBlurAmount = clamp(result.coverBlurAmount, 0, MAX_COVER_BLUR_AMOUNT)
  result.coverBlurDarken = clamp(result.coverBlurDarken, 0, 1)
  result.backgroundImageBlur = clamp(result.backgroundImageBlur, 0, 100)
  result.backgroundImageAlpha = clamp(result.backgroundImageAlpha, 0, 1)
  result.backgroundImageDim = clamp(result.backgroundImageDim, 0, 0.8)
  result.enhancedAdvancedBlurRadius = Math.round(
    clamp(result.enhancedAdvancedBlurRadius, ENHANCED_BLUR_RADIUS_MIN, ENHANCED_BLUR_RADIUS_MAX) / ENHANCED_BLUR_RADIUS_STEP,
  ) * ENHANCED_BLUR_RADIUS_STEP
  result.maxCacheSize = clampInteger(
    result.maxCacheSize,
    MIN_MEDIA_CACHE_SIZE_MB,
    MAX_MEDIA_CACHE_SIZE_MB,
  )
  result.localLyricsApiPort = normalizeLyricsApiPort(result.localLyricsApiPort)
  result.volume = clamp(result.volume, 0, 1)
  result.audioOutputDevice = result.audioOutputDevice.trim()
  result.playbackSpeed = normalizePlaybackSpeed(result.playbackSpeed)
  result.playbackPitch = normalizePlaybackPitch(result.playbackPitch)
  result.loudnessGainMb = clamp(Math.round(result.loudnessGainMb), 0, 1500)
  result.volumeBalance = normalizeVolumeBalance(result.volumeBalance)
  result.equalizerBands = result.equalizerBands.slice(0, 5).map(value => clamp(Math.round(value), -1500, 1500))
  while (result.equalizerBands.length < 5) result.equalizerBands.push(0)
  const effects = source.audioEffects as { version?: unknown } | undefined
  result.audioEffects = !Object.prototype.hasOwnProperty.call(source, 'audioEffects') || effects?.version === 0
    ? migrateLegacyAudioEffects(result)
    : normalizeAudioEffectsSettings(source.audioEffects)
  // 旧 EQ 已转入 native DSP，关闭旧开关避免两套滤波器叠加
  result.equalizerEnabled = false
  result.desktopLyrics = normalizeDesktopLyricsStyle(result.desktopLyrics)
  result.karaoke = normalizeKaraokeSettings(result.karaoke)
  result.shortcutBindings = normalizeShortcutBindings(result.shortcutBindings)
  return result
}

function normalizeYouTubePlaybackSource(value: string): YouTubePlaybackSource {
  let source = value.trim().toLowerCase()
  if (source === 'vision_os') source = 'visionos'
  else if (source === 'androidvr') source = 'android_vr'
  else if (source === 'creator') source = 'web_creator'
  return YOUTUBE_PLAYBACK_SOURCES.find(option => option === source) ?? 'automatic'
}

function normalizeChoice(value: string, allowed: string[], fallback: string): string {
  const normalized = value.trim()
  return allowed.includes(normalized) ? normalized : fallback
}

function canonicalNeteaseQuality(value: string): string {
  return value.trim() === 'high' ? 'higher' : value
}

/** 歌词来源的默认偏移：按 50ms 对齐并夹到 ±5000ms（Android normalizeLyricDefaultOffsetMs）；非数值回到默认 */
export function normalizeLyricDefaultOffset(value: number, fallback: number): number {
  if (!Number.isFinite(value)) return fallback
  const aligned = Math.round(value / LYRIC_DEFAULT_OFFSET_STEP_MS) * LYRIC_DEFAULT_OFFSET_STEP_MS
  return Math.min(LYRIC_DEFAULT_OFFSET_RANGE_MS, Math.max(-LYRIC_DEFAULT_OFFSET_RANGE_MS, aligned)) || 0
}

export function normalizeLyricEmphasisThresholdMs(value: number): number {
  if (!Number.isFinite(value)) return LYRIC_EMPHASIS_THRESHOLD_DEFAULT_MS
  const aligned = Math.round(Math.round(value) / LYRIC_EMPHASIS_THRESHOLD_STEP_MS) * LYRIC_EMPHASIS_THRESHOLD_STEP_MS
  return Math.min(LYRIC_EMPHASIS_THRESHOLD_MAX_MS, Math.max(LYRIC_EMPHASIS_THRESHOLD_MIN_MS, aligned))
}

/** 声道平衡 -1（只剩左声道）～1（只剩右声道），按 0.01 取整；非数值时居中（对齐 Android） */
export function normalizeVolumeBalance(value: number): number {
  if (!Number.isFinite(value)) return 0
  return Math.round(Math.min(1, Math.max(-1, value)) * 100) / 100 || 0
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, Number.isFinite(value) ? value : min))
}

function clampInteger(value: number, min: number, max: number): number {
  return clamp(Math.round(value), min, max)
}

// 与 Android 一样按 0.05 对齐，坏输入恢复原速和原调
export function normalizePlaybackSpeed(value: unknown): number {
  return normalizePlaybackParameter(value, 0.1, 4)
}

export function normalizePlaybackPitch(value: unknown): number {
  return normalizePlaybackParameter(value, 0.25, 2)
}

function normalizePlaybackParameter(value: unknown, min: number, max: number): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return 1
  return Math.round(Math.min(max, Math.max(min, value)) * 20) / 20
}

function sameSnapshot(left: AppSettings, right: AppSettings): boolean {
  return JSON.stringify(left) === JSON.stringify(right)
}

function hasTauriBridge(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window
}

function writeLegacyShadow(snapshot: AppSettings) {
  if (typeof localStorage === 'undefined') return
  for (const [settingKey, legacyKey] of Object.entries(LEGACY_KEYS)) {
    const value = snapshot[settingKey as SettingKey]
    localStorage.setItem(`${LEGACY_PREFIX}${legacyKey}`, JSON.stringify(value))
  }
  localStorage.setItem('theme-mode', snapshot.darkMode)
  localStorage.setItem('theme-color', snapshot.themeColor)
  localStorage.setItem('locale', snapshot.locale)
}

export const useSettingsStore = defineStore('settings', () => {
  const initial = normalizeSnapshot(readLegacySnapshot())
  const darkMode = ref<ThemeMode>(initial.darkMode)
  const themeColor = ref(initial.themeColor)
  const uiScale = ref(initial.uiScale)
  const textScale = ref(initial.textScale)
  const backgroundTint = ref(initial.backgroundTint)
  const backgroundTintStrength = ref(initial.backgroundTintStrength)
  const appIcon = ref(initial.appIcon)
  const appFontFamily = ref(initial.appFontFamily)
  const lyricFontFamily = ref(initial.lyricFontFamily)
  const locale = ref(initial.locale)
  const defaultScreen = ref(initial.defaultScreen)
  const libraryTabOrder = ref<LibraryTabKey[]>(initial.libraryTabOrder)
  const homeLayout = ref<HomeLayout>(initial.homeLayout)
  const closeToTray = ref(initial.closeToTray)
  const lightweightMode = ref(initial.lightweightMode)
  const autostartToTray = ref(initial.autostartToTray)
  const showCoverBadge = ref(initial.showCoverBadge)
  const showNowPlayingTitle = ref(initial.showNowPlayingTitle)
  const showToolbarDock = ref(initial.showToolbarDock)
  const showQualitySwitch = ref(initial.showQualitySwitch)
  const showAudioCodec = ref(initial.showAudioCodec)
  const showAudioSpec = ref(initial.showAudioSpec)
  const showAudioBitrate = ref(initial.showAudioBitrate)
  const showAudioFormat = ref(initial.showAudioFormat)
  const showAudioChannels = ref(initial.showAudioChannels)
  const showAudioSampleRate = ref(initial.showAudioSampleRate)
  const showAudioBitDepth = ref(initial.showAudioBitDepth)
  const lyricFontScale = ref(initial.lyricFontScale)
  const lyricTranslationScale = ref(initial.lyricTranslationScale)
  const crossfade = ref(initial.crossfade)
  const normalizeVolume = ref(initial.normalizeVolume)
  const multichannelDrc = ref(initial.multichannelDrc)
  const volumeBalance = ref(initial.volumeBalance)
  const fadeIn = ref(initial.fadeIn)
  const fadeInDuration = ref(initial.fadeInDuration)
  const fadeOutDuration = ref(initial.fadeOutDuration)
  const crossfadeNext = ref(initial.crossfadeNext)
  const crossfadeInDuration = ref(initial.crossfadeInDuration)
  const crossfadeOutDuration = ref(initial.crossfadeOutDuration)
  const keepProgress = ref(initial.keepProgress)
  const rememberLongFormProgress = ref(initial.rememberLongFormProgress)
  const trackMoodEnabled = ref(initial.trackMoodEnabled)
  const trackInsightSource = ref(initial.trackInsightSource)
  const biliSponsorBlockEnabled = ref(initial.biliSponsorBlockEnabled)
  const keepPlaybackMode = ref(initial.keepPlaybackMode)
  const prevRestartsTrack = ref(initial.prevRestartsTrack)
  const dislikeListInPlaybackEnabled = ref(initial.dislikeListInPlaybackEnabled)
  const doubleClickPlay = ref(initial.doubleClickPlay)
  const localLibrarySortBy = ref<LocalLibrarySortBy>(initial.localLibrarySortBy)
  const localLibrarySortDescending = ref(initial.localLibrarySortDescending)
  const showTranslation = ref(initial.showTranslation)
  const showRomanization = ref(initial.showRomanization)
  const lyricBlur = ref(initial.lyricBlur)
  const lyricBlurAmount = ref(initial.lyricBlurAmount)
  const lyricEmphasisThresholdMs = ref(initial.lyricEmphasisThresholdMs)
  const cloudMusicOffset = ref(initial.cloudMusicOffset)
  const qqMusicOffset = ref(initial.qqMusicOffset)
  const kugouOffset = ref(initial.kugouOffset)
  const lrclibOffset = ref(initial.lrclibOffset)
  const amllTtmlOffset = ref(initial.amllTtmlOffset)
  const biliCcSubtitleOffset = ref(initial.biliCcSubtitleOffset)
  const biliCcSubtitleEnabled = ref(initial.biliCcSubtitleEnabled)
  const biliCcSubtitleLanguage = ref(initial.biliCcSubtitleLanguage)
  const biliCcSubtitleAiFallback = ref(initial.biliCcSubtitleAiFallback)
  const coverStyle = ref<CoverStyle>(initial.coverStyle)
  const advancedLyrics = ref(initial.advancedLyrics)
  const preferWordTimedLyrics = ref(initial.preferWordTimedLyrics)
  const lyricWordAlignmentEnabled = ref(initial.lyricWordAlignmentEnabled)
  const defaultLyricSource = ref<DefaultLyricSource>(initial.defaultLyricSource)
  const dynamicBackground = ref(initial.dynamicBackground)
  const colorMode = ref<ColorMode>(initial.colorMode)
  const audioReactive = ref(initial.audioReactive)
  const lowPerformanceMode = ref(initial.lowPerformanceMode)
  const coverBlurBg = ref(initial.coverBlurBg)
  const coverBlurAmount = ref(initial.coverBlurAmount)
  const coverBlurDarken = ref(initial.coverBlurDarken)
  const neteaseQuality = ref(initial.neteaseQuality)
  const qqMusicQuality = ref(initial.qqMusicQuality)
  const youtubeQuality = ref(initial.youtubeQuality)
  const biliQuality = ref(initial.biliQuality)
  const youtubePlaybackSource = ref(initial.youtubePlaybackSource)
  const youtubeContentLanguage = ref(initial.youtubeContentLanguage)
  const youtubeContentCountry = ref(initial.youtubeContentCountry)
  const youtubeHideExplicit = ref(initial.youtubeHideExplicit)
  const youtubeHideMusicVideos = ref(initial.youtubeHideMusicVideos)
  const neteaseAutoSourceSwitch = ref(initial.neteaseAutoSourceSwitch)
  const neteaseLocalSourceFallback = ref(initial.neteaseLocalSourceFallback)
  const neteasePlayHistorySyncEnabled = ref(initial.neteasePlayHistorySyncEnabled)
  const biliPlayHistorySyncEnabled = ref(initial.biliPlayHistorySyncEnabled)
  const serverPlayHistorySyncEnabled = ref(initial.serverPlayHistorySyncEnabled)
  const bypassProxy = ref(initial.bypassProxy)
  const networkProxyEndpoint = ref(initial.networkProxyEndpoint)
  const networkDohEndpoint = ref(initial.networkDohEndpoint)
  const internationalizationEnabled = ref(initial.internationalizationEnabled)
  const exploreSearchHistoryEnabled = ref(initial.exploreSearchHistoryEnabled)
  const backgroundImageUri = ref(initial.backgroundImageUri)
  const backgroundImageBlur = ref(initial.backgroundImageBlur)
  const backgroundImageAlpha = ref(initial.backgroundImageAlpha)
  const backgroundImageDim = ref(initial.backgroundImageDim)
  const enhancedAdvancedBlur = ref(initial.enhancedAdvancedBlur)
  const enhancedAdvancedBlurRadius = ref(initial.enhancedAdvancedBlurRadius)
  const devModeEnabled = ref(initial.devModeEnabled)
  const logToFile = ref(initial.logToFile)
  const logLevel = ref(initial.logLevel)
  const maxCacheSize = ref(initial.maxCacheSize)
  const downloadNameTemplate = ref(initial.downloadNameTemplate)
  const downloadDir = ref(initial.downloadDir)
  const mediaCacheDir = ref(initial.mediaCacheDir)
  const downloadParallelism = ref(initial.downloadParallelism)
  const downloadAutoFillMetadata = ref(initial.downloadAutoFillMetadata)
  const downloadEmbedLyrics = ref(initial.downloadEmbedLyrics)
  const downloadFollowPlaybackQuality = ref(initial.downloadFollowPlaybackQuality)
  const downloadNeteaseQuality = ref(initial.downloadNeteaseQuality)
  const downloadQqMusicQuality = ref(initial.downloadQqMusicQuality)
  const downloadYoutubeQuality = ref(initial.downloadYoutubeQuality)
  const downloadBiliQuality = ref(initial.downloadBiliQuality)
  const ltServerUrl = ref(initial.ltServerUrl)
  const ltNickname = ref(initial.ltNickname)
  const ltAllowMemberControl = ref(initial.ltAllowMemberControl)
  const ltAutoPauseOnMemberChange = ref(initial.ltAutoPauseOnMemberChange)
  const ltShareAudioLinks = ref(initial.ltShareAudioLinks)
  const volume = ref(initial.volume)
  const audioOutputDevice = ref(initial.audioOutputDevice)
  const audioExclusiveMode = ref(initial.audioExclusiveMode)
  const playbackSpeed = ref(initial.playbackSpeed)
  const playbackPitch = ref(initial.playbackPitch)
  const vinylEffectEnabled = ref(initial.vinylEffectEnabled)
  const audioEffects = ref(initial.audioEffects)
  const loudnessGainMb = ref(initial.loudnessGainMb)
  const equalizerEnabled = ref(initial.equalizerEnabled)
  const equalizerPresetId = ref(initial.equalizerPresetId)
  const equalizerBands = ref([...initial.equalizerBands])
  const desktopLyrics = ref<DesktopLyricsStyle>(initial.desktopLyrics)
  const karaoke = ref<KaraokeSettings>(initial.karaoke)
  const showMenuBarLyrics = ref(initial.showMenuBarLyrics)
  const localLyricsApiEnabled = ref(initial.localLyricsApiEnabled)
  const localLyricsApiPort = ref(initial.localLyricsApiPort)
  const shortcutBindings = ref<ShortcutBindings>(initial.shortcutBindings)
  const globalShortcutsEnabled = ref(initial.globalShortcutsEnabled)

  const settingRefs: SettingRefs = {
    darkMode, themeColor, uiScale, textScale, backgroundTint, backgroundTintStrength, appIcon, appFontFamily, lyricFontFamily, locale, defaultScreen, libraryTabOrder, homeLayout, closeToTray, lightweightMode, autostartToTray, showCoverBadge,
    showNowPlayingTitle, showToolbarDock, showQualitySwitch, showAudioCodec,
    showAudioSpec, lyricFontScale, lyricTranslationScale, crossfade, normalizeVolume, multichannelDrc, volumeBalance, fadeIn,
    showAudioBitrate, showAudioFormat, showAudioChannels, showAudioSampleRate, showAudioBitDepth,
    fadeInDuration, fadeOutDuration, crossfadeNext, crossfadeInDuration,
    crossfadeOutDuration, keepProgress, rememberLongFormProgress, trackMoodEnabled, trackInsightSource, biliSponsorBlockEnabled, keepPlaybackMode, prevRestartsTrack, dislikeListInPlaybackEnabled,
    doubleClickPlay,
    localLibrarySortBy, localLibrarySortDescending, showTranslation,
    showRomanization, lyricBlur, lyricBlurAmount, lyricEmphasisThresholdMs, cloudMusicOffset, qqMusicOffset, kugouOffset, lrclibOffset,
    amllTtmlOffset, biliCcSubtitleOffset, biliCcSubtitleEnabled, biliCcSubtitleLanguage, biliCcSubtitleAiFallback, coverStyle,
    advancedLyrics, preferWordTimedLyrics, lyricWordAlignmentEnabled, defaultLyricSource, dynamicBackground, colorMode, audioReactive,
    lowPerformanceMode, coverBlurBg,
    coverBlurAmount, coverBlurDarken, neteaseQuality, qqMusicQuality,
    youtubeQuality, biliQuality, bypassProxy, networkProxyEndpoint, networkDohEndpoint,
    internationalizationEnabled, exploreSearchHistoryEnabled,
    youtubePlaybackSource, youtubeContentLanguage, youtubeContentCountry, youtubeHideExplicit, youtubeHideMusicVideos,
    neteaseAutoSourceSwitch, neteaseLocalSourceFallback,
    neteasePlayHistorySyncEnabled, biliPlayHistorySyncEnabled, serverPlayHistorySyncEnabled,
    backgroundImageUri, backgroundImageBlur, backgroundImageAlpha, backgroundImageDim, enhancedAdvancedBlur,
    enhancedAdvancedBlurRadius, devModeEnabled,
    logToFile, logLevel,
    maxCacheSize, downloadNameTemplate, downloadDir, mediaCacheDir, ltServerUrl, ltNickname,
    downloadParallelism, downloadAutoFillMetadata, downloadEmbedLyrics,
    downloadFollowPlaybackQuality, downloadNeteaseQuality, downloadQqMusicQuality,
    downloadYoutubeQuality, downloadBiliQuality,
    ltAllowMemberControl, ltAutoPauseOnMemberChange, ltShareAudioLinks, volume, audioOutputDevice, audioExclusiveMode,
    playbackSpeed, playbackPitch, vinylEffectEnabled, audioEffects, loudnessGainMb, equalizerEnabled, equalizerPresetId,
    equalizerBands, desktopLyrics, karaoke, showMenuBarLyrics, localLyricsApiEnabled, localLyricsApiPort, shortcutBindings, globalShortcutsEnabled,
  }

  const isHydrated = ref(false)
  let hydrationPromise: Promise<void> | null = null
  let persistTimer: ReturnType<typeof setTimeout> | null = null
  // 最近一次与后端一致的设置；applySnapshot 换掉对象型设置会触发 deep watch，内容没变时不再重复保存
  let syncedSnapshot: AppSettings | null = null
  // 同一份值的响应式出口：依赖后端已采用设置的动作（如重拉 YouTube 目录）按它变化触发，防抖保存成功也算
  const savedSnapshot = shallowRef<AppSettings | null>(null)
  // 已发出但尚未完成的保存；完成后后端会是这个值，跳过判断要以它为准
  let pendingSnapshot: AppSettings | null = null
  // 保存串行执行，后发出的写入一定后落盘
  let persistChain: Promise<void> = Promise.resolve()

  function snapshot(): AppSettings {
    const result = { formatVersion: SETTINGS_FORMAT_VERSION } as AppSettings
    for (const key of Object.keys(settingRefs) as SettingKey[]) {
      ;(result as unknown as Record<string, unknown>)[key] = settingRefs[key].value
    }
    result.equalizerBands = [...equalizerBands.value]
    return normalizeSnapshot(result)
  }

  function applySnapshot(value: unknown) {
    const next = normalizeSnapshot(value)
    for (const key of Object.keys(settingRefs) as SettingKey[]) {
      const nextValue = next[key]
      if (key === 'equalizerBands') {
        equalizerBands.value = [...nextValue as number[]]
      } else {
        ;(settingRefs[key] as Ref<unknown>).value = nextValue
      }
    }
  }

  /** 立即保存；结果为 false 表示后端没写进去，依赖新设置的后续动作应当放弃 */
  function persistNow(): Promise<boolean> {
    const next = snapshot()
    pendingSnapshot = next
    writeLegacyShadow(next)
    const run = persistChain.then(() => save(next))
    persistChain = run.then(() => undefined)
    return run
  }

  function markSynced(value: AppSettings) {
    syncedSnapshot = value
    savedSnapshot.value = value
  }

  function adoptLoaded() {
    const current = snapshot()
    markSynced(current)
    writeLegacyShadow(current)
  }

  async function save(next: AppSettings): Promise<boolean> {
    try {
      const saved = await invoke<AppSettings | undefined>('save_settings', { settings: next })
      const accepted = saved ? normalizeSnapshot(saved) : next
      markSynced(accepted)
      // Rust 会再规整一遍（去空白、夹范围）；保存期间没有新改动时采用它，两边不必等到重启才一致
      if (saved && sameSnapshot(snapshot(), next) && !sameSnapshot(accepted, next)) {
        applySnapshot(saved)
      }
      return true
    } catch (error) {
      // 浏览器开发模式没有 Rust bridge 时仍保留 localStorage 兼容缓存
      if (!hasTauriBridge()) return true
      log.error('save_settings failed:', error)
      return false
    } finally {
      if (pendingSnapshot === next) pendingSnapshot = null
    }
  }

  function schedulePersist() {
    if (!isHydrated.value) return
    if (persistTimer) clearTimeout(persistTimer)
    persistTimer = setTimeout(() => {
      persistTimer = null
      const expected = pendingSnapshot ?? syncedSnapshot
      if (expected && sameSnapshot(snapshot(), expected)) return
      void persistNow()
    }, 180)
  }

  async function hydrate() {
    if (hydrationPromise) return hydrationPromise
    hydrationPromise = (async () => {
      try {
        const loaded = await invoke<SettingsLoadResult>('get_settings')
        const legacy = readLegacySnapshot()
        const shouldMigrate = !loaded.persisted && hasLegacySnapshot()
        applySnapshot(loaded.persisted ? loaded.settings : legacy)
        isHydrated.value = true
        if (shouldMigrate || !loaded.persisted) await persistNow()
        else adoptLoaded()
      } catch {
        applySnapshot(readLegacySnapshot())
        isHydrated.value = true
        // 没有后端时只维护 localStorage 影子，读入本身不算改动
        adoptLoaded()
      }
    })()
    return hydrationPromise
  }

  watch(Object.values(settingRefs), schedulePersist, { deep: true })

  return {
    isHydrated, hydrate, snapshot, applySnapshot, persistNow, savedSnapshot,
    darkMode, themeColor, uiScale, textScale, backgroundTint, backgroundTintStrength, appIcon, appFontFamily, lyricFontFamily, locale, coverStyle,
    defaultScreen, libraryTabOrder, homeLayout, closeToTray, lightweightMode, autostartToTray, showCoverBadge, showNowPlayingTitle, showToolbarDock,
    showQualitySwitch, showAudioCodec, showAudioSpec, lyricFontScale, lyricTranslationScale,
    showAudioBitrate, showAudioFormat, showAudioChannels, showAudioSampleRate, showAudioBitDepth,
    crossfade, normalizeVolume, multichannelDrc, volumeBalance, fadeIn, fadeInDuration, fadeOutDuration,
    crossfadeNext, crossfadeInDuration, crossfadeOutDuration,
    keepProgress, rememberLongFormProgress, trackMoodEnabled, trackInsightSource, biliSponsorBlockEnabled, keepPlaybackMode, prevRestartsTrack, dislikeListInPlaybackEnabled, doubleClickPlay,
    localLibrarySortBy, localLibrarySortDescending, showTranslation, showRomanization,
    lyricBlur, lyricBlurAmount, lyricEmphasisThresholdMs,
    cloudMusicOffset, qqMusicOffset, kugouOffset, lrclibOffset, amllTtmlOffset,
    biliCcSubtitleOffset, biliCcSubtitleEnabled, biliCcSubtitleLanguage, biliCcSubtitleAiFallback,
    advancedLyrics, preferWordTimedLyrics, lyricWordAlignmentEnabled, defaultLyricSource, dynamicBackground,
    colorMode, audioReactive, lowPerformanceMode, coverBlurBg, coverBlurAmount, coverBlurDarken,
    neteaseQuality, qqMusicQuality, youtubeQuality, biliQuality, bypassProxy, networkProxyEndpoint, networkDohEndpoint,
    youtubePlaybackSource, youtubeContentLanguage, youtubeContentCountry, youtubeHideExplicit, youtubeHideMusicVideos,
    neteaseAutoSourceSwitch, neteaseLocalSourceFallback,
    neteasePlayHistorySyncEnabled, biliPlayHistorySyncEnabled, serverPlayHistorySyncEnabled,
    internationalizationEnabled, exploreSearchHistoryEnabled, backgroundImageUri, backgroundImageBlur,
    backgroundImageAlpha, backgroundImageDim, enhancedAdvancedBlur, enhancedAdvancedBlurRadius,
    devModeEnabled, logToFile, logLevel, maxCacheSize, downloadNameTemplate,
    downloadDir, mediaCacheDir, ltServerUrl, ltNickname, ltAllowMemberControl,
    downloadParallelism, downloadAutoFillMetadata, downloadEmbedLyrics,
    downloadFollowPlaybackQuality, downloadNeteaseQuality, downloadQqMusicQuality,
    downloadYoutubeQuality, downloadBiliQuality,
    ltAutoPauseOnMemberChange, ltShareAudioLinks, volume, audioOutputDevice, audioExclusiveMode, playbackSpeed, playbackPitch, vinylEffectEnabled, audioEffects,
    loudnessGainMb, equalizerEnabled, equalizerPresetId, equalizerBands, desktopLyrics, karaoke, showMenuBarLyrics, localLyricsApiEnabled, localLyricsApiPort,
    shortcutBindings, globalShortcutsEnabled,
  }
})
