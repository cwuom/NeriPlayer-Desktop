import type { TrackInfo } from '@/types/track'
import { asArray, asString, dig } from '@/utils/json'

/**
 * YouTube 内容偏好（对齐 Android YouTubeContentSettings / YouTubeCatalogPolicy）
 *
 * 语言、地区列表与 Rust 端 api::youtube::content 保持一致，由单测对照两边源码；
 * 地区不含 CN：gl=CN 时 InnerTube 整个目录为空
 */
export const YOUTUBE_CONTENT_LANGUAGES = [
  'ar', 'bg', 'cs', 'da', 'de', 'el', 'en', 'en-GB', 'en-NG', 'es', 'et', 'fi', 'fr', 'he', 'hi',
  'hr', 'hu', 'id', 'it', 'ja', 'ko', 'lt', 'lv', 'ms', 'nl', 'no', 'pl', 'pt', 'pt-BR', 'ro',
  'ru', 'sk', 'sr', 'sv', 'th', 'tr', 'uk', 'vi', 'zh', 'zh-CN', 'zh-TW',
] as const

export const YOUTUBE_CONTENT_COUNTRIES = [
  'AE', 'AR', 'AU', 'BR', 'CA', 'CL', 'CO', 'DE', 'EG', 'ES', 'FR', 'GB', 'HK', 'ID', 'IN', 'IT',
  'JP', 'KR', 'MX', 'MY', 'NG', 'NL', 'PE', 'PH', 'PL', 'RU', 'SA', 'SG', 'TH', 'TR', 'TW', 'US',
  'VN', 'ZA',
] as const

export type YouTubeContentLabel = 'EXPLICIT' | 'MUSIC_VIDEO' | 'EXPLICIT_MUSIC_VIDEO'

export interface YouTubeContentPreferences {
  /** 应用界面语言，充当 Android 的系统 locale */
  locale: string
  youtubeContentLanguage: string
  youtubeContentCountry: string
  youtubeHideExplicit: boolean
  youtubeHideMusicVideos: boolean
}

export interface YouTubeRequestLocale {
  hl: string
  gl: string
}

/** 界面语言没选内容语言、地区时推导出的 hl/gl，与 Rust system_locale_for_ui + resolve_locale 一致 */
const UI_DERIVED_LOCALES: Record<string, YouTubeRequestLocale> = {
  'zh-CN': { hl: 'zh-CN', gl: 'JP' },
  'zh-TW': { hl: 'zh-TW', gl: 'TW' },
  ja: { hl: 'ja', gl: 'JP' },
  en: { hl: 'en-US', gl: 'US' },
}

export function derivedYouTubeLocale(uiLocale: string): YouTubeRequestLocale {
  return UI_DERIVED_LOCALES[uiLocale] ?? UI_DERIVED_LOCALES['zh-CN']
}

export function resolveYouTubeContentLocale(prefs: YouTubeContentPreferences): YouTubeRequestLocale {
  const derived = derivedYouTubeLocale(prefs.locale)
  const language = (YOUTUBE_CONTENT_LANGUAGES as readonly string[]).includes(prefs.youtubeContentLanguage)
    ? prefs.youtubeContentLanguage : ''
  const country = (YOUTUBE_CONTENT_COUNTRIES as readonly string[]).includes(prefs.youtubeContentCountry)
    ? prefs.youtubeContentCountry : ''
  return { hl: language || derived.hl, gl: country || derived.gl }
}

/**
 * 目录缓存按 hl/gl 区分；filters 为 true 时连同过滤开关一起区分（对齐 Android catalogKey）。
 * 歌单详情缓存存的是全量曲目，过滤只在展示时做，所以不带过滤开关
 */
export function youtubeCatalogKey(prefs: YouTubeContentPreferences, filters = false): string {
  const { hl, gl } = resolveYouTubeContentLocale(prefs)
  const key = `${hl}/${gl}`
  return filters ? `${key}/${prefs.youtubeHideExplicit}/${prefs.youtubeHideMusicVideos}` : key
}

/**
 * 详情缓存键要用后端实际采用的偏好：设置是防抖保存的，前端刚改、还没存下时后端仍按旧目录返回，
 * 拿前端的新值记键会把旧目录的结果当成新目录缓存。还没读到存档时返回 null，不用缓存
 */
export function savedYouTubeCatalogKey(saved: YouTubeContentPreferences | null | undefined, filters = false): string | null {
  return saved ? youtubeCatalogKey(saved, filters) : null
}

export function hidesYouTubeContent(label: YouTubeContentLabel | null | undefined, prefs: Pick<YouTubeContentPreferences, 'youtubeHideExplicit' | 'youtubeHideMusicVideos'>): boolean {
  if (!label) return false
  const explicit = label === 'EXPLICIT' || label === 'EXPLICIT_MUSIC_VIDEO'
  const video = label === 'MUSIC_VIDEO' || label === 'EXPLICIT_MUSIC_VIDEO'
  return (prefs.youtubeHideExplicit && explicit) || (prefs.youtubeHideMusicVideos && video)
}

/** 歌单详情只在展示时过滤，保留原顺序；全量曲目仍用于缓存和收藏（对齐 Android visiblePlaylistSongs） */
export function visibleYouTubeTracks(
  tracks: TrackInfo[],
  labels: Readonly<Record<string, YouTubeContentLabel>>,
  prefs: Pick<YouTubeContentPreferences, 'youtubeHideExplicit' | 'youtubeHideMusicVideos'>,
): TrackInfo[] {
  if (!prefs.youtubeHideExplicit && !prefs.youtubeHideMusicVideos) return tracks
  return tracks.filter(track => !hidesYouTubeContent(labels[track.id], prefs))
}

function hasExplicitBadge(renderer: unknown): boolean {
  return ['badges', 'subtitleBadges'].some(key => asArray(dig(renderer, key)).some(badge =>
    dig(badge, 'musicInlineBadgeRenderer', 'icon', 'iconType') === 'MUSIC_EXPLICIT_BADGE'))
}

type PlayableType = 'song' | 'video'

const MUSIC_CONFIG_PATH = ['watchEndpoint', 'watchEndpointMusicSupportedConfigs', 'watchEndpointMusicConfig', 'musicVideoType']

function musicVideoType(renderer: unknown): string {
  const candidates = [
    dig(renderer, 'overlay', 'musicItemThumbnailOverlayRenderer', 'content', 'musicPlayButtonRenderer',
      'playNavigationEndpoint', ...MUSIC_CONFIG_PATH),
    dig(renderer, 'navigationEndpoint', ...MUSIC_CONFIG_PATH),
  ]
  return (candidates.map(asString).find(value => !!value?.trim()) ?? '').toUpperCase()
}

// 用 Map 而不是对象字面量：标签是外部文本，不能命中 constructor 之类的原型属性
const PLAYABLE_TYPE_LABELS = new Map<string, PlayableType>([
  ['song', 'song'], ['songs', 'song'], ['歌曲', 'song'], ['曲', 'song'],
  ['video', 'video'], ['videos', 'video'], ['视频', 'video'], ['mv', 'video'],
])

function typeFromLabel(label: string | undefined): PlayableType | null {
  return PLAYABLE_TYPE_LABELS.get((label ?? '').trim().toLowerCase().replace(/ /g, '')) ?? null
}

function textParts(node: unknown): string[] {
  const runs = dig(node, 'runs')
  if (Array.isArray(runs)) {
    return runs.map(run => String(dig(run, 'text') ?? '').trim())
      .filter(text => text && ![...text].every(char => '•·|'.includes(char)))
  }
  return String(asString(dig(node, 'simpleText')) ?? '').split(/[•·|]/).map(part => part.trim()).filter(Boolean)
}

function playableType(renderer: unknown): PlayableType | null {
  const type = musicVideoType(renderer)
  if (type.includes('ATV')) return 'song'
  if (type.includes('OMV') || type.includes('UGC')) return 'video'
  return typeFromLabel(textParts(dig(renderer, 'flexColumns', 1, 'musicResponsiveListItemFlexColumnRenderer', 'text'))[0])
    ?? typeFromLabel(textParts(dig(renderer, 'subtitle'))[0])
}

function twoRowVideoId(renderer: unknown): string {
  const menuIds = asArray(dig(renderer, 'menu', 'menuRenderer', 'items')).flatMap(item => [
    dig(item, 'menuNavigationItemRenderer', 'navigationEndpoint', 'watchEndpoint', 'videoId'),
    dig(item, 'menuServiceItemRenderer', 'serviceEndpoint', 'queueAddEndpoint', 'queueTarget', 'videoId'),
    dig(item, 'menuServiceItemRenderer', 'serviceEndpoint', 'queueAddEndpoint', 'queueTarget', 'onEmptyQueue', 'watchEndpoint', 'videoId'),
  ])
  const titleIds = asArray(dig(renderer, 'flexColumns', 0, 'musicResponsiveListItemFlexColumnRenderer', 'text', 'runs'))
    .map(run => dig(run, 'navigationEndpoint', 'watchEndpoint', 'videoId'))
  return [
    dig(renderer, 'navigationEndpoint', 'watchEndpoint', 'videoId'),
    dig(renderer, 'overlay', 'musicItemThumbnailOverlayRenderer', 'content', 'musicPlayButtonRenderer',
      'playNavigationEndpoint', 'watchEndpoint', 'videoId'),
    dig(renderer, 'playlistItemData', 'videoId'),
    ...titleIds,
    ...menuIds,
  ].map(asString).find(value => !!value?.trim()) ?? ''
}

/** 类型不明时，两行卡片能直接播放就按 MV 处理，列表行按歌曲处理（对齐 Android isMusicVideo） */
export function isYouTubeMusicVideo(renderer: unknown, twoRow = false): boolean {
  const type = playableType(renderer)
  if (type) return type === 'video'
  return twoRow && !!twoRowVideoId(renderer)
}

/** 与 Rust content_label 同一规则：MUSIC_EXPLICIT_BADGE 为露骨，OMV/UGC 为 MV */
export function youtubeContentLabel(renderer: unknown, options: { knownVideo?: boolean; twoRow?: boolean } = {}): YouTubeContentLabel | null {
  const explicit = hasExplicitBadge(renderer)
  const video = !!options.knownVideo || isYouTubeMusicVideo(renderer, !!options.twoRow)
  if (explicit && video) return 'EXPLICIT_MUSIC_VIDEO'
  if (explicit) return 'EXPLICIT'
  return video ? 'MUSIC_VIDEO' : null
}
