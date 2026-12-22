import type { TrackInfo } from '@/types/track'
import type { HomePlaylist } from '@/modules/library/neteaseHome'

export interface HomeFeedShelf {
  title: string
  items: HomeFeedItem[]
  /** 有货架续页的货架带上它，后续页补回的条目按它合并回原货架 */
  continuationKey?: string
}

export interface HomeFeedItem {
  title: string
  subtitle: string
  coverUrl: string
  browseId?: string
  videoId?: string
  pageType?: string
  durationMs?: number
  /** 副标题里带歌手页链接的歌手，多位用 " / " 连接 */
  artist?: string
  /** 副标题里带专辑页链接的专辑 */
  album?: string
}

/** 首页卡片：缺省是歌单；专辑同样进歌单详情页，歌手进创作者页 */
export interface YoutubeHomeCard extends HomePlaylist {
  cardType?: 'album' | 'artist'
  subtitle?: string
}

export interface YoutubeHomeSection {
  key: string
  title: string
  titleKey: string
  icon: string
  kind: 'songs' | 'playlists'
  songs: TrackInfo[]
  playlists: YoutubeHomeCard[]
}

export type YoutubeHomeItemKind = 'track' | 'playlist' | 'album' | 'artist'

const GUESS_KEYWORDS = ['猜你喜欢', 'guess you like', 'recommended for you']
const DAILY_KEYWORDS = ['每日发现', 'daily discover', 'discover daily']
const SONG_KEYWORDS = [
  '再听一遍', '老歌重温', '翻唱与混音', '每日发现', '猜你喜欢',
  'listen again', 'oldies', 'covers and remixes', 'daily discover',
]
const SONG_TYPE_LABELS = new Set(['song', 'songs', '歌曲', '曲', 'video', 'videos', '视频', 'mv'])
/** 播放量、订阅者等统计片段的关键词（对齐 Android SEARCH_STAT_TOKENS），与 Rust search.rs 的 SEARCH_STAT_TOKENS 保持一致 */
export const YOUTUBE_STAT_TOKENS = [
  '播放', '观看', 'views', 'view', 'listeners', 'listener', 'monthly', '观众', '订阅者', 'subscriber',
  'wiedergaben', 'aufrufe', 'reproducciones', 'visualizaciones', 'visualizações', 'vues', 'écoutes',
  '視聴', '再生', '조회', '회 재생',
] as const

/** 必须带数字才算统计：名字里含 view、monthly 等子串的歌手（如 Preview）不能被丢掉 */
export function looksLikeYoutubeStatText(text: string): boolean {
  const normalized = text.trim().toLowerCase()
  return /\p{Nd}/u.test(normalized) && YOUTUBE_STAT_TOKENS.some(token => normalized.includes(token))
}

function matchesKeywords(title: string, keywords: string[]): boolean {
  const normalize = (value: string) => value.toLowerCase().replace(/[\s·•・/\\|:_-]+/g, '')
  const normalized = normalize(title)
  return keywords.some(keyword => normalized.includes(normalize(keyword)))
}

function isSongShelf(shelf: HomeFeedShelf): boolean {
  if (!shelf.items.length) return false
  const playableCount = shelf.items.filter(item => item.videoId?.trim()).length
  return playableCount > 0 && (playableCount === shelf.items.length || matchesKeywords(shelf.title, SONG_KEYWORDS))
}

function homeItemRoute(item: HomeFeedItem): { browseId: string; pageType: string } {
  return { browseId: item.browseId?.trim() ?? '', pageType: item.pageType?.trim().toUpperCase() ?? '' }
}

function pageTypeHomeItemKind(pageType: string): YoutubeHomeItemKind | null {
  if (pageType.endsWith('_ALBUM')) return 'album'
  if (pageType.endsWith('_PLAYLIST')) return 'playlist'
  return pageType.endsWith('_ARTIST') || pageType.endsWith('_USER_CHANNEL') ? 'artist' : null
}

/** 排在 videoId 之前判断的导航目标；没有页面类型时只有专辑、歌手前缀能抢在歌曲前面 */
function browseHomeItemKind(browseId: string, pageType: string): YoutubeHomeItemKind | null {
  if (!browseId) return null
  if (pageType) return pageTypeHomeItemKind(pageType)
  if (browseId.startsWith('MPRE')) return 'album'
  return browseId.startsWith('UC') ? 'artist' : null
}

/// 先看页面类型，没有页面类型再看 browseId 前缀，都不是时有 videoId 才算歌曲（对齐 Android internationalHomeKind）
export function youtubeHomeItemKind(item: HomeFeedItem): YoutubeHomeItemKind | null {
  const { browseId, pageType } = homeItemRoute(item)
  const routed = browseHomeItemKind(browseId, pageType)
  if (routed) return routed
  if (item.videoId?.trim()) return 'track'
  return !pageType && browseId.startsWith('VL') ? 'playlist' : null
}

function toCard(item: HomeFeedItem): YoutubeHomeCard | null {
  const kind = youtubeHomeItemKind(item)
  const id = item.browseId?.trim()
  if (!kind || kind === 'track' || !id) return null
  const card: YoutubeHomeCard = { id, name: item.title, coverUrl: item.coverUrl, trackCount: 0, playCount: 0 }
  return kind === 'playlist' ? card : { ...card, cardType: kind, subtitle: item.subtitle }
}

function toPlaylist(item: HomeFeedItem): HomePlaylist | null {
  const id = item.browseId?.trim() ?? ''
  if (!id) return null
  const pageType = item.pageType?.trim().toUpperCase() ?? ''
  if (pageType ? !pageType.includes('PLAYLIST') : !id.startsWith('VL')) return null
  return { id, name: item.title, coverUrl: item.coverUrl, trackCount: 0, playCount: 0 }
}

function isSubtitleCredit(part: string): boolean {
  return !!part && !SONG_TYPE_LABELS.has(part.toLowerCase().replace(/ /g, ''))
    && !/^\d+(?::\d+)+$/.test(part)
    && !looksLikeYoutubeStatText(part)
}

function subtitleCredits(subtitle: string, sectionTitle: string): { artist: string; album: string } {
  const [artist, album] = subtitle.split(/[•·|]/).map(part => part.trim()).filter(isSubtitleCredit)
  return { artist: artist || 'YouTube Music', album: album || sectionTitle }
}

function homeTrackCredits(item: HomeFeedItem, sectionTitle: string): { artist: string; album: string } {
  const fallback = subtitleCredits(item.subtitle, sectionTitle)
  const linkedArtist = item.artist?.trim() ?? ''
  return {
    artist: linkedArtist || fallback.artist,
    album: item.album?.trim() || (linkedArtist ? sectionTitle : fallback.album),
  }
}

function validDurationMs(value: number | undefined): number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : 0
}

/** 首页和探索页信息流里的歌曲卡片转成可播放曲目；优先用副标题里链接到的歌手和专辑，没有链接时
 * 副标题去掉类型、时长和播放量后取歌手和专辑，专辑缺失时用货架标题（对齐 Android toPlayableSongItem） */
export function homeFeedItemToTrack(item: HomeFeedItem, sectionTitle: string): TrackInfo | null {
  const videoId = item.videoId?.trim()
  if (!videoId) return null
  const { artist, album } = homeTrackCredits(item, sectionTitle)
  const durationMs = validDurationMs(item.durationMs)
  return {
    id: `youtube:${videoId}`, title: item.title, artist, album, durationMs,
    coverUrl: item.coverUrl, audioUrl: '', source: 'youtube',
    syncPayload: {
      id: videoId, name: item.title, artist, album, durationMs, coverUrl: item.coverUrl,
      mediaUri: `ytmusic://video/${videoId}`, channelId: 'youtube_music', audioId: videoId,
    },
  }
}

function songSection(shelf: HomeFeedShelf, key: string, titleKey = '', title = shelf.title, icon = 'explore'): YoutubeHomeSection {
  return {
    key, title, titleKey, icon, kind: 'songs',
    songs: shelf.items.flatMap((item, index) => {
      const song = homeFeedItemToTrack(item, shelf.title)
      return song ? [{ ...song, playlistKey: `youtube-home:${key}:${index}:${song.id}` }] : []
    }),
    playlists: [],
  }
}

export function buildYoutubeHomeSections(shelves: HomeFeedShelf[]): YoutubeHomeSection[] {
  const sections: YoutubeHomeSection[] = []
  const guessIndex = shelves.findIndex(shelf => isSongShelf(shelf) && matchesKeywords(shelf.title, GUESS_KEYWORDS))
  const dailyIndex = shelves.findIndex((shelf, index) => index !== guessIndex && isSongShelf(shelf) && matchesKeywords(shelf.title, DAILY_KEYWORDS))
  if (guessIndex >= 0) sections.push(songSection(shelves[guessIndex], 'youtube_guess', 'home.youtube_guess', '猜你喜欢', 'radar'))
  if (dailyIndex >= 0) sections.push(songSection(shelves[dailyIndex], 'youtube_daily', 'home.youtube_daily', '每日发现'))

  const recommendations: HomePlaylist[] = []
  const seen = new Set<string>()
  for (const shelf of shelves) {
    for (const item of shelf.items) {
      const playlist = toPlaylist(item)
      if (!playlist || seen.has(playlist.id)) continue
      seen.add(playlist.id)
      recommendations.push(playlist)
      if (recommendations.length === 24) break
    }
    if (recommendations.length === 24) break
  }
  if (recommendations.length) sections.push({
    key: 'youtube_more', title: '更多推荐', titleKey: 'home.youtube_more', icon: 'star',
    kind: 'playlists', songs: [], playlists: recommendations,
  })

  shelves.forEach((shelf, index) => {
    if (index === guessIndex || index === dailyIndex) return
    const key = `youtube_shelf:${index}:${shelf.title}`
    if (isSongShelf(shelf)) {
      sections.push(songSection(shelf, key))
      return
    }
    const playlists = shelf.items.flatMap(item => toCard(item) ?? [])
    if (playlists.length) sections.push({ key, title: shelf.title, titleKey: '', icon: 'explore', kind: 'playlists', songs: [], playlists })
  })
  return sections
}

const cardKind = (card: YoutubeHomeCard): YoutubeHomeItemKind => card.cardType ?? 'playlist'

/** 去掉用户不看的内容类型，货架因此空了就整个不显示（对齐 Android InternationalHomeLayout.visibleFeedKinds） */
export function filterYoutubeHomeKinds(sections: YoutubeHomeSection[], visibleKinds: readonly string[]): YoutubeHomeSection[] {
  return sections.flatMap((section) => {
    if (section.kind === 'songs') return visibleKinds.includes('track') ? [section] : []
    const playlists = section.playlists.filter(card => visibleKinds.includes(cardKind(card)))
    return playlists.length ? [{ ...section, playlists }] : []
  })
}
