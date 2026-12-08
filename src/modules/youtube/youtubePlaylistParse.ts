/**
 * YouTube Music InnerTube 响应解析
 * 覆盖 library / playlist detail 多种布局
 */
import type { TrackInfo } from '@/types/track'
import { asArray, asRecord, asString, dig, objectChildren, type JsonRecord } from '@/utils/json'
import { upgradeYouTubeThumbnailUrl } from '@/utils/trackCover'
import { youtubeContentLabel, type YouTubeContentLabel } from './youtubeContent'

export interface YoutubePlaylistMeta {
  playlistName: string
  subtitle: string
  coverUrl: string
}

export interface YoutubeLibraryPlaylist {
  id: string
  name: string
  coverUrl: string
  trackCount: number
  description?: string
}

export interface YoutubeHomeFeedItem {
  title: string
  subtitle: string
  coverUrl: string
  browseId?: string
  videoId?: string
  pageType?: string
  durationMs?: number
  /** 副标题里带歌手页链接的片段，多位歌手用 " / " 连接 */
  artist?: string
  /** 副标题里带专辑页链接的片段 */
  album?: string
}

export interface YoutubeHomeFeedShelf {
  title: string
  items: YoutubeHomeFeedItem[]
  /** 货架自己的续页 token，补全这个货架剩下的条目 */
  continuation?: string
}

/** 单个货架续页带回的条目，以及这个货架的下一个 token */
export interface YoutubeHomeShelfContinuation {
  items: YoutubeHomeFeedItem[]
  continuation?: string
}

function rendererContinuation(renderer: unknown): string {
  for (const item of asArray(dig(renderer, 'continuations'))) {
    const token = firstNonBlank(dig(item, 'nextContinuationData', 'continuation'))
    if (token) return token
  }
  return ''
}

function itemsContinuation(items: unknown): string {
  for (const item of asArray(items)) {
    const token = firstNonBlank(dig(item, 'continuationItemRenderer', 'continuationEndpoint', 'continuationCommand', 'token'))
    if (token) return token
  }
  return ''
}

function appendedContinuationItems(data: unknown): unknown[] | undefined {
  for (const action of asArray(dig(data, 'onResponseReceivedActions'))) {
    const items = dig(action, 'appendContinuationItemsAction', 'continuationItems')
    if (Array.isArray(items)) return items
  }
  return undefined
}

/// 首屏在首个 tab 的 sectionList，整页续页在 sectionListContinuation（对齐 Android findHomeSectionListRenderer）
function homeSectionList(data: unknown): unknown {
  const layout = dig(data, 'contents', 'singleColumnBrowseResultsRenderer') || dig(data, 'contents', 'twoColumnBrowseResultsRenderer')
  return dig(layout, 'tabs', 0, 'tabRenderer', 'content', 'sectionListRenderer')
    || dig(data, 'contents', 'sectionListRenderer')
    || dig(data, 'continuationContents', 'sectionListContinuation')
}

function homeSections(data: unknown): unknown[] {
  const contents = dig(homeSectionList(data), 'contents')
  return Array.isArray(contents) ? contents : asArray(appendedContinuationItems(data))
}

/// 轮播货架必须带标题头，没有的多半是广告位（对齐 Android homeShelfRenderer）
function homeShelfRenderer(section: unknown): unknown {
  const carousel = asRecord(dig(section, 'musicCarouselShelfRenderer'))
  if (carousel && asRecord(dig(carousel, 'header', 'musicCarouselShelfBasicHeaderRenderer'))) return carousel
  return asRecord(dig(section, 'musicShelfRenderer')) || asRecord(dig(section, 'gridRenderer'))
}

interface HomeBrowseRoute {
  browseId: string
  pageType: string
}

function homeBrowseRoute(browseEndpoint: unknown): HomeBrowseRoute {
  return {
    browseId: asString(dig(browseEndpoint, 'browseId'))?.trim() ?? '',
    pageType: asString(dig(browseEndpoint, 'browseEndpointContextSupportedConfigs', 'browseEndpointContextMusicConfig', 'pageType')) ?? '',
  }
}

function browseEndpointInRuns(runs: unknown): unknown {
  for (const run of asArray(runs)) {
    const endpoint = dig(run, 'navigationEndpoint', 'browseEndpoint')
    if (endpoint) return endpoint
  }
  return undefined
}

/// 卡片自己没有导航时退回标题链接（对齐 Android homeItemRoute）
function homeItemRoute(renderer: unknown): HomeBrowseRoute {
  return homeBrowseRoute(dig(renderer, 'navigationEndpoint', 'browseEndpoint')
    || browseEndpointInRuns(dig(renderer, 'flexColumns', 0, 'musicResponsiveListItemFlexColumnRenderer', 'text', 'runs')))
}

function linkedRouteRole({ browseId, pageType }: HomeBrowseRoute): 'artist' | 'album' | null {
  if (browseId.startsWith('UC') || pageType.endsWith('_ARTIST')) return 'artist'
  return browseId.startsWith('MPRE') || browseId.includes('release_detail') || pageType.endsWith('_ALBUM') ? 'album' : null
}

/// 只认带歌手页 / 专辑页链接的片段，纯文本的类型、播放量和时长都不算（对齐 Android homeLinkedMetadata）
function homeLinkedMetadata(runs: unknown[]): { artist: string; album: string } {
  const artists = new Set<string>()
  let album = ''
  for (const run of runs) {
    const endpoint = dig(run, 'navigationEndpoint', 'browseEndpoint')
    const text = asString(dig(run, 'text'))?.trim() ?? ''
    if (!endpoint || !text) continue
    const role = linkedRouteRole(homeBrowseRoute(endpoint))
    if (role === 'artist') artists.add(text)
    else if (role === 'album') album = text
  }
  return { artist: [...artists].join(' / '), album }
}

interface HomeItemText {
  title: string
  subtitle: string
  /** 标题以外的 runs，从中找歌手页 / 专辑页链接 */
  metadataRuns: unknown[]
}

/// 列表行的标题、副标题分散在各个 flexColumn，两行卡片直接放在 title / subtitle
function homeItemText(renderer: JsonRecord, responsive: boolean): HomeItemText {
  if (!responsive) {
    return { title: extractText(renderer.title), subtitle: extractText(renderer.subtitle), metadataRuns: asArray(dig(renderer.subtitle, 'runs')) }
  }
  const columns = renderer.flexColumns
  return {
    title: extractColumnText(columns, 0, 'musicResponsiveListItemFlexColumnRenderer'),
    subtitle: extractColumnText(columns, 1, 'musicResponsiveListItemFlexColumnRenderer'),
    metadataRuns: asArray(columns).slice(1).flatMap(column => asArray(dig(column, 'musicResponsiveListItemFlexColumnRenderer', 'text', 'runs'))),
  }
}

function optionalText(value: string): string | undefined {
  return value || undefined
}

function parseHomeItem(item: unknown): YoutubeHomeFeedItem | null {
  const responsive = asRecord(dig(item, 'musicResponsiveListItemRenderer'))
  const renderer = responsive || asRecord(dig(item, 'musicTwoRowItemRenderer'))
  if (!renderer) return null
  const { title, subtitle, metadataRuns } = homeItemText(renderer, !!responsive)
  if (!title.trim()) return null
  const { artist, album } = homeLinkedMetadata(metadataRuns)
  const route = homeItemRoute(renderer)
  return {
    title,
    subtitle,
    coverUrl: extractMusicThumbnailUrl(renderer.thumbnailRenderer || renderer.thumbnail),
    browseId: optionalText(route.browseId),
    videoId: optionalText(firstNonBlank(dig(renderer, 'navigationEndpoint', 'watchEndpoint', 'videoId'), extractTrackVideoId(renderer))),
    pageType: optionalText(route.pageType),
    durationMs: parseDurationTextToMs(extractTrackDurationText(renderer) || extractDurationFromRuns(renderer.subtitle)),
    artist: optionalText(artist),
    album: optionalText(album),
  }
}

function parseHomeItems(contents: unknown): YoutubeHomeFeedItem[] {
  return asArray(contents).flatMap(item => parseHomeItem(item) ?? [])
}

/// 一页里的货架：轮播、列表与网格都算，只剩续页 token 的空货架也保留以便之后补全（对齐 Android parseHomeShelfPages）
export function parseYouTubeHomeFeed(data: unknown): YoutubeHomeFeedShelf[] {
  return homeSections(data).flatMap((section) => {
    const renderer = homeShelfRenderer(section)
    if (!renderer) return []
    const contents = Array.isArray(dig(renderer, 'contents')) ? dig(renderer, 'contents') : dig(renderer, 'items')
    const items = parseHomeItems(contents)
    const continuation = rendererContinuation(renderer) || itemsContinuation(contents)
    if (!items.length && !continuation) return []
    const title = extractText(dig(renderer, 'header', 'musicCarouselShelfBasicHeaderRenderer', 'title')
      || dig(renderer, 'header', 'gridHeaderRenderer', 'title')
      || dig(renderer, 'title'))
    return [{ title, items, ...(continuation ? { continuation } : {}) }]
  })
}

/** 整页续页的 token：sectionList 自带的 continuations，或页尾的 continuationItemRenderer */
export function extractYouTubeHomeContinuation(data: unknown): string {
  return rendererContinuation(homeSectionList(data)) || itemsContinuation(homeSections(data))
}

const SHELF_CONTINUATION_KEYS = [
  ['gridContinuation', 'items'],
  ['musicPlaylistShelfContinuation', 'contents'],
  ['musicShelfContinuation', 'contents'],
  ['musicCarouselShelfContinuation', 'contents'],
] as const

/// 单个货架的续页：continuationContents 里的货架续页或 append 动作（对齐 Android findBrowseItemsContinuation）
export function parseYouTubeHomeShelfContinuation(data: unknown): YoutubeHomeShelfContinuation {
  for (const [rendererKey, itemsKey] of SHELF_CONTINUATION_KEYS) {
    const renderer = asRecord(dig(data, 'continuationContents', rendererKey))
    if (!renderer) continue
    const contents = renderer[itemsKey]
    const continuation = rendererContinuation(renderer) || itemsContinuation(contents)
    return { items: parseHomeItems(contents), ...(continuation ? { continuation } : {}) }
  }
  const appended = appendedContinuationItems(data)
  const continuation = itemsContinuation(appended)
  return { items: parseHomeItems(appended), ...(continuation ? { continuation } : {}) }
}

function joinRuns(runs: unknown[]): string {
  return runs.map((r) => dig(r, 'text') || '').join('')
}

function extractText(node: unknown): string {
  if (typeof node === 'string') return node
  const runs = dig(node, 'runs')
  if (Array.isArray(runs)) return joinRuns(asArray(runs))
  return asString(dig(node, 'simpleText')) ?? ''
}

function lastThumbnailUrl(thumbnails: unknown): string {
  const list = asArray(thumbnails)
  if (list.length === 0) return ''
  return String(dig(list[list.length - 1], 'url') || '')
}

function extractMusicThumbnailUrl(thumbnailNode: unknown): string {
  if (!thumbnailNode) return ''
  const candidates = [
    dig(thumbnailNode, 'musicThumbnailRenderer', 'thumbnail', 'thumbnails'),
    dig(thumbnailNode, 'croppedSquareThumbnailRenderer', 'thumbnail', 'thumbnails'),
    dig(thumbnailNode, 'thumbnail', 'thumbnails'),
    dig(thumbnailNode, 'thumbnails'),
  ]
  for (const list of candidates) {
    const url = lastThumbnailUrl(list)
    if (url) return upgradeYouTubeThumbnailUrl(url)
  }
  return ''
}

function parseDurationTextToMs(text: string): number {
  if (!text) return 0
  const parts = text.split(':').map(Number)
  if (parts.some(n => Number.isNaN(n))) return 0
  if (parts.length === 2) return (parts[0] * 60 + parts[1]) * 1000
  if (parts.length === 3) return (parts[0] * 3600 + parts[1] * 60 + parts[2]) * 1000
  return 0
}

function looksLikeDuration(text: string): boolean {
  if (!text || !text.includes(':')) return false
  const parts = text.split(':')
  return parts.length >= 2 && parts.every(p => /^\d+$/.test(p.trim()))
}

function extractColumnText(columns: unknown, index: number, rendererKey: string): string {
  return extractText(dig(columns, index, rendererKey, 'text'))
}

/// 在 runs 里从后往前找"3:45"式时长片段
/// 布局改版后时长常混在副标题 runs（"Artist • Album • 3:45"）里，
/// 整段拼接后无法通过 looksLikeDuration，需要按 run 粒度扫描
function extractDurationFromRuns(textNode: unknown): string {
  const runs = asArray(dig(textNode, 'runs'))
  for (let i = runs.length - 1; i >= 0; i--) {
    const text = String(dig(runs[i], 'text') || '').trim()
    if (looksLikeDuration(text)) return text
  }
  return ''
}

/// 多路径提取曲目时长文本：fixedColumns 任意列 → flexColumns 整列 → flexColumns runs
function extractTrackDurationText(renderer: unknown): string {
  const fixed = asArray(dig(renderer, 'fixedColumns'))
  for (let i = 0; i < fixed.length; i++) {
    const text = extractColumnText(fixed, i, 'musicResponsiveListItemFixedColumnRenderer')
    if (looksLikeDuration(text)) return text
  }

  const flex = asArray(dig(renderer, 'flexColumns'))
  for (let i = 0; i < flex.length; i++) {
    const text = extractColumnText(flex, i, 'musicResponsiveListItemFlexColumnRenderer')
    if (looksLikeDuration(text)) return text
  }
  // 跳过第 0 列（标题），避免把形如"3:05"的歌名误判成时长
  for (let i = 1; i < flex.length; i++) {
    const text = extractDurationFromRuns(dig(flex, i, 'musicResponsiveListItemFlexColumnRenderer', 'text'))
    if (text) return text
  }

  // 普通 YouTube 视频布局兜底（playlistVideoRenderer 等）：
  // 时长不在列里，而在 lengthText / lengthSeconds 字段
  const lengthText = extractText(dig(renderer, 'lengthText'))
  if (looksLikeDuration(lengthText)) return lengthText
  const lengthSeconds = Number(dig(renderer, 'lengthSeconds'))
  if (Number.isFinite(lengthSeconds) && lengthSeconds > 0) {
    const total = Math.floor(lengthSeconds)
    return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, '0')}`
  }
  return ''
}

function firstNonBlank(...values: unknown[]): string {
  for (const value of values) {
    if (typeof value === 'string' && value.trim()) return value.trim()
  }
  return ''
}

function extractVideoIdFromRuns(runs: unknown): string {
  for (const run of asArray(runs)) {
    const videoId = dig(run, 'navigationEndpoint', 'watchEndpoint', 'videoId')
    if (typeof videoId === 'string' && videoId.trim()) return videoId.trim()
  }
  return ''
}

function extractVideoIdFromMenu(menu: unknown): string {
  for (const item of asArray(dig(menu, 'menuRenderer', 'items'))) {
    const nav = dig(item, 'menuNavigationItemRenderer', 'navigationEndpoint', 'watchEndpoint', 'videoId')
    if (typeof nav === 'string' && nav.trim()) return nav.trim()
    const queue = dig(item, 'menuServiceItemRenderer', 'serviceEndpoint', 'queueAddEndpoint', 'queueTarget', 'videoId')
    if (typeof queue === 'string' && queue.trim()) return queue.trim()
  }
  return ''
}

/** 多路径提取 videoId：overlay / playlistItemData / runs / menu */
export function extractTrackVideoId(renderer: unknown): string {
  if (!renderer) return ''
  return firstNonBlank(
    dig(renderer, 'overlay', 'musicItemThumbnailOverlayRenderer', 'content', 'musicPlayButtonRenderer',
      'playNavigationEndpoint', 'watchEndpoint', 'videoId'),
    dig(renderer, 'playlistItemData', 'videoId'),
    extractVideoIdFromRuns(dig(renderer, 'flexColumns', 0, 'musicResponsiveListItemFlexColumnRenderer', 'text', 'runs')),
    extractVideoIdFromMenu(dig(renderer, 'menu')),
    dig(renderer, 'navigationEndpoint', 'watchEndpoint', 'videoId'),
  )
}

function isMusicPlaylistBrowseId(browseId: string, browseEndpoint?: unknown): boolean {
  if (!browseId) return false
  if (browseId.startsWith('VL') || browseId.startsWith('PL') || browseId.startsWith('OLAK5uy_')) {
    return true
  }
  const pageType = dig(browseEndpoint, 'browseEndpointContextSupportedConfigs', 'browseEndpointContextMusicConfig', 'pageType')
  return pageType === 'MUSIC_PAGE_TYPE_PLAYLIST' || pageType === 'MUSIC_PAGE_TYPE_AUDIOBOOK'
}

/// 只认“数字 + 曲目单位”；副标题里的年份、“N 天前”之类不是曲目数，认不出时返回 0（对齐 Android parseTrackCount）
function parseTrackCount(subtitle: string): number {
  const match = subtitle.trim().match(/([0-9][0-9,]*)\s*(?:首歌|首歌曲?|首|曲|集|songs?|tracks?|videos?|episodes?)/i)
  if (!match) return 0
  return Number(match[1].replace(/,/g, '')) || 0
}

function walkSections(root: unknown): unknown[] {
  const sections: unknown[] = []

  const singleTabs = dig(root, 'contents', 'singleColumnBrowseResultsRenderer', 'tabs')
  const twoTabs = dig(root, 'contents', 'twoColumnBrowseResultsRenderer', 'tabs')
  for (const tabs of [singleTabs, twoTabs]) {
    for (const tab of asArray(tabs)) {
      const content = dig(tab, 'tabRenderer', 'content')
      sections.push(...asArray(dig(content, 'sectionListRenderer', 'contents')))
      sections.push(
        ...asArray(dig(content, 'richGridRenderer', 'contents'))
          .map((c) => dig(c, 'richSectionRenderer', 'content') || c)
          .filter(Boolean),
      )
    }
  }

  // secondaryContents 常见于双栏歌单详情
  sections.push(...asArray(dig(root, 'contents', 'twoColumnBrowseResultsRenderer', 'secondaryContents', 'sectionListRenderer', 'contents')))
  sections.push(...asArray(dig(root, 'contents', 'sectionListRenderer', 'contents')))

  return sections
}

function collectGridItems(root: unknown): unknown[] {
  const items: unknown[] = []
  for (const section of walkSections(root)) {
    items.push(...asArray(dig(section, 'gridRenderer', 'items')))
    items.push(...asArray(dig(section, 'musicShelfRenderer', 'contents')))
    items.push(...asArray(dig(section, 'musicCarouselShelfRenderer', 'contents')))
  }

  // 深搜 musicTwoRowItemRenderer（库页布局多变）
  const stack: unknown[] = [root]
  const seen = new Set<object>()
  while (stack.length) {
    const node = stack.pop()
    if (!node || typeof node !== 'object' || seen.has(node)) continue
    seen.add(node)
    const twoRow = dig(node, 'musicTwoRowItemRenderer')
    if (twoRow) items.push({ musicTwoRowItemRenderer: twoRow })
    stack.push(...objectChildren(node))
    if (seen.size > 5000) break
  }
  return items
}

function parseLibraryPlaylistRenderer(
  renderer: unknown,
  requirePlaylistEndpoint: boolean,
): YoutubeLibraryPlaylist | null {
  const browseEndpoint = dig(renderer, 'navigationEndpoint', 'browseEndpoint')
  const browseId = String(dig(browseEndpoint, 'browseId') || '').trim()
  const name = extractText(dig(renderer, 'title'))
  if (!browseId || !name) return null
  if (requirePlaylistEndpoint && !isMusicPlaylistBrowseId(browseId, browseEndpoint)) {
    return null
  }
  const subtitle = extractText(dig(renderer, 'subtitle'))
  return {
    id: browseId,
    name,
    coverUrl: extractMusicThumbnailUrl(dig(renderer, 'thumbnailRenderer') || dig(renderer, 'thumbnail')),
    trackCount: parseTrackCount(subtitle),
    description: subtitle || undefined,
  }
}

/// 在任意深度找第一个满足条件的节点
///
/// YouTube 的 ViewModel 结构层级深且改版频繁，写死路径极易失效，
/// 这里按"找得到就用"的方式解析，结构小改不会直接把列表打空。
function findFirst(root: unknown, predicate: (node: object) => boolean): object | null {
  const stack: unknown[] = [root]
  const seen = new Set<object>()
  while (stack.length) {
    const node = stack.pop()
    if (!node || typeof node !== 'object' || seen.has(node)) continue
    seen.add(node)
    if (predicate(node)) return node
    stack.push(...objectChildren(node))
  }
  return null
}

function collectStrings(root: unknown, key: string, limit = 8): string[] {
  const out: string[] = []
  const stack: unknown[] = [root]
  const seen = new Set<object>()
  while (stack.length && out.length < limit) {
    const node = stack.pop()
    if (!node || typeof node !== 'object' || seen.has(node)) continue
    seen.add(node)
    const value = dig(node, key)
    if (typeof value === 'string' && value.trim()) out.push(value.trim())
    stack.push(...objectChildren(node))
  }
  return out
}

/// 解析 lockupViewModel（YouTube 的新 ViewModel 架构）
///
/// 库页在 2026 年已从 musicTwoRowItemRenderer 迁到 lockupViewModel，
/// 只认旧渲染器会让「已登录但云端歌单为空」——请求成功、响应有内容，
/// 但一条都解析不出来。
function parseLockupViewModel(lockup: unknown): YoutubeLibraryPlaylist | null {
  if (!lockup) return null

  const browseEndpoint = findFirst(lockup, (node) => typeof dig(node, 'browseId') === 'string')
  const rawId = String(dig(browseEndpoint, 'browseId') || dig(lockup, 'contentId') || '').trim()
  if (!rawId) return null
  // contentId 可能是裸的 PL...，YouTube Music 的歌单 browseId 需要 VL 前缀
  const id = rawId.startsWith('VL') || rawId.startsWith('OLAK5uy_') ? rawId : `VL${rawId}`

  const titleNode = findFirst(
    dig(lockup, 'metadata') ?? lockup,
    (node) => (asString(dig(node, 'content'))?.trim().length ?? 0) > 0,
  )
  const name = String(dig(titleNode, 'content') || '').trim()
  if (!name) return null

  const imageNode = findFirst(
    dig(lockup, 'contentImage') ?? lockup,
    (node) => asArray(dig(node, 'sources')).length > 0,
  )
  const sources = asArray(dig(imageNode, 'sources'))
  const coverUrl = String(
    dig(sources, sources.length - 1, 'url')
      || dig(sources, 0, 'url')
      || '',
  )

  // 第一条 content 是标题本身，后面的才是「N 首歌曲」这类描述
  const subtitle = collectStrings(dig(lockup, 'metadata') ?? lockup, 'content')
    .filter((text) => text !== name)
    .join(' · ')

  return {
    id,
    name,
    coverUrl,
    trackCount: parseTrackCount(subtitle),
    description: subtitle || undefined,
  }
}

/** 解析 FEmusic_liked_playlists / 库内歌单列表 */
export function parseYouTubeLibraryPlaylists(data: unknown): YoutubeLibraryPlaylist[] {
  const playlists: YoutubeLibraryPlaylist[] = []
  const seen = new Set<string>()

  const tryPush = (item: YoutubeLibraryPlaylist | null, strict: boolean) => {
    if (!item) return
    if (strict && !isMusicPlaylistBrowseId(item.id)) return
    if (!item.id || seen.has(item.id)) return
    seen.add(item.id)
    playlists.push(item)
  }

  // 优先 grid
  for (const section of walkSections(data)) {
    for (const item of asArray(dig(section, 'gridRenderer', 'items'))) {
      tryPush(
        parseLibraryPlaylistRenderer(dig(item, 'musicTwoRowItemRenderer'), false),
        false,
      )
      tryPush(parseLockupViewModel(dig(item, 'lockupViewModel')), false)
    }
  }

  // 回退：全量 twoRow + shelf
  for (const item of collectGridItems(data)) {
    tryPush(
      parseLibraryPlaylistRenderer(dig(item, 'musicTwoRowItemRenderer'), true),
      true,
    )
  }

  // 最后回退：深搜 lockupViewModel
  // 新架构下 grid/shelf 的外层容器也换了名字，按类型深搜才不会漏
  const stack: unknown[] = [data]
  const visited = new Set<object>()
  while (stack.length) {
    const node = stack.pop()
    if (!node || typeof node !== 'object' || visited.has(node)) continue
    visited.add(node)
    const lockup = dig(node, 'lockupViewModel')
    if (lockup) {
      tryPush(parseLockupViewModel(lockup), false)
    }
    stack.push(...objectChildren(node))
  }
  return playlists
}

function findPlaylistShelfContents(root: unknown): unknown[] {
  const sections = walkSections(root)
  for (const section of sections) {
    const playlistShelf = asArray(dig(section, 'musicPlaylistShelfRenderer', 'contents'))
    if (playlistShelf.length) return playlistShelf
    const musicShelf = asArray(dig(section, 'musicShelfRenderer', 'contents'))
    if (musicShelf.length) return musicShelf
  }

  const continuation =
    dig(root, 'continuationContents', 'musicPlaylistShelfContinuation', 'contents')
    || dig(root, 'continuationContents', 'musicShelfContinuation', 'contents')
  if (Array.isArray(continuation)) return asArray(continuation)

  for (const action of asArray(dig(root, 'onResponseReceivedActions'))) {
    const items = asArray(dig(action, 'appendContinuationItemsAction', 'continuationItems'))
    if (items.length) return items
  }

  // 后端分页合并后的兜底字段
  const merged = asArray(dig(root, '_neriMergedContinuationItems'))
  if (merged.length) return merged

  return []
}

/** 歌单页头里用来补齐曲目行的信息 */
interface PlaylistContext {
  isAlbum: boolean
  title: string
  /** 专辑页是专辑歌手，普通歌单是创建者 */
  artist: string
  coverUrl: string
}

export interface YouTubePlaylistParseOptions {
  /** 路由里的 browseId：MPRE 专辑页的响应不一定带 OLAK5uy_ 标记 */
  browseId?: string
}

/// 路由 browseId 是 MPRE 专辑页或 OLAK5uy_ 专辑歌单（对齐 Android isYouTubeMusicAlbum）
function isAlbumBrowseId(browseId: string): boolean {
  const id = browseId.trim()
  return id.startsWith('MPRE') || id.replace(/^VL/, '').startsWith('OLAK5uy_')
}

/// 专辑页（MPREb_）的规范链接和页头播放按钮都指向 OLAK5uy_ 专辑歌单，普通歌单不会
function isAlbumDetail(data: unknown, header: unknown): boolean {
  const canonical = asString(dig(data, 'microformat', 'microformatDataRenderer', 'urlCanonical')) ?? ''
  if (canonical.includes('list=OLAK5uy_')) return true
  return collectStrings(dig(header, 'buttons'), 'playlistId').some(id => id.startsWith('OLAK5uy_'))
}

function findPlaylistContext(data: unknown, browseId: string): PlaylistContext | null {
  const header = findPlaylistHeaderRenderer(data)
  if (!header) return null
  return {
    isAlbum: isAlbumBrowseId(browseId) || isAlbumDetail(data, header),
    title: extractText(dig(header, 'title')).trim(),
    artist: extractText(dig(header, 'straplineTextOne')).trim(),
    coverUrl: extractHeaderCoverUrl(header),
  }
}

/// 专辑页的曲目行通常不带封面，个别行只带视频截图；歌手列常为空，第三列是播放量而不是专辑名，
/// 所以封面、歌手、专辑都拿页头的专辑信息。普通歌单只在行内缺字段时兜底：
/// 歌手用创建者、专辑用歌单名、封面用视频缩略图（对齐 Android buildYouTubeMusicPlaylistSong）
function parseListItemTrack(renderer: unknown, context: PlaylistContext | null = null): TrackInfo | null {
  const flexColumns = dig(renderer, 'flexColumns')
  const videoId = extractTrackVideoId(renderer)
  const title = extractColumnText(flexColumns, 0, 'musicResponsiveListItemFlexColumnRenderer')
  if (!videoId || !title.trim()) return null

  const durationMs = parseDurationTextToMs(extractTrackDurationText(renderer))
  const coverUrl = (context?.isAlbum ? context.coverUrl : '')
    || extractMusicThumbnailUrl(dig(renderer, 'thumbnail'))
    || `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`

  const artist = extractColumnText(flexColumns, 1, 'musicResponsiveListItemFlexColumnRenderer')
    || context?.artist
    || ''
  const album = (context?.isAlbum ? '' : extractColumnText(flexColumns, 2, 'musicResponsiveListItemFlexColumnRenderer'))
    || context?.title
    || ''

  return {
    id: `youtube:${videoId}`,
    title: title.trim(),
    artist: artist || '',
    album: album || '',
    durationMs,
    coverUrl,
    audioUrl: '',
    source: 'youtube',
    syncPayload: {
      id: videoId,
      name: title.trim(),
      artist: artist || '',
      album: album || '',
      durationMs,
      coverUrl,
      mediaUri: `ytmusic://video/${videoId}`,
      channelId: 'youtube_music',
      audioId: videoId,
    },
  }
}

export interface YouTubePlaylistTracks {
  tracks: TrackInfo[]
  /** 曲目 id → 内容标签，没有标签的曲目不出现；详情不在后端过滤，展示时按偏好隐藏 */
  contentLabels: Record<string, YouTubeContentLabel>
}

/** 解析歌单详情曲目列表（含 secondaryContents / continuation） */
export function parseYouTubePlaylistTracks(data: unknown, options: YouTubePlaylistParseOptions = {}): TrackInfo[] {
  return parseYouTubePlaylistDetailTracks(data, options).tracks
}

/** 曲目连同露骨 / MV 标签一起解析（对齐 Android parsePlaylistTrack 的 contentLabel） */
export function parseYouTubePlaylistDetailTracks(data: unknown, options: YouTubePlaylistParseOptions = {}): YouTubePlaylistTracks {
  const result: TrackInfo[] = []
  const contentLabels: Record<string, YouTubeContentLabel> = {}
  const seen = new Set<string>()
  const context = findPlaylistContext(data, options.browseId ?? '')
  const accept = (renderer: unknown) => {
    const track = parseListItemTrack(renderer, context)
    if (!track || seen.has(track.id)) return
    seen.add(track.id)
    result.push(track)
    const label = youtubeContentLabel(renderer)
    if (label) contentLabels[track.id] = label
  }
  for (const item of findPlaylistShelfContents(data)) {
    const renderer = dig(item, 'musicResponsiveListItemRenderer')
    if (renderer) accept(renderer)
  }

  // 兜底：深搜 list item
  if (result.length === 0) visitNestedListItems(data, accept)

  return { tracks: result, contentLabels }
}

/// 遍历的节点数设上限，异常庞大的响应不至于卡住解析
function visitNestedListItems(data: unknown, visit: (renderer: unknown) => void): void {
  const stack: unknown[] = [data]
  const visited = new Set<object>()
  while (stack.length) {
    const node = stack.pop()
    if (!node || typeof node !== 'object' || visited.has(node)) continue
    visited.add(node)
    const listItem = dig(node, 'musicResponsiveListItemRenderer')
    if (listItem) visit(listItem)
    stack.push(...objectChildren(node))
    if (visited.size > 8000) break
  }
}

/**
 * 定位歌单页 header renderer.
 * 新版 YTM 把 musicResponsiveHeaderRenderer 放在
 * contents.twoColumnBrowseResultsRenderer.tabs[0]...sectionListRenderer.contents 里,
 * 旧版才在 data.header 下; 对齐 Android findPlaylistHeaderRenderer.
 */
function findPlaylistHeaderRenderer(data: unknown): unknown {
  const header = dig(data, 'header')
  const editableHeader = dig(header, 'musicEditablePlaylistDetailHeaderRenderer', 'header')
  const topLevel =
    dig(header, 'musicImmersiveHeaderRenderer')
    || dig(header, 'musicDetailHeaderRenderer')
    || dig(editableHeader, 'musicDetailHeaderRenderer')
    || dig(editableHeader, 'musicResponsiveHeaderRenderer')
    || dig(header, 'musicVisualHeaderRenderer')
    || dig(header, 'musicResponsiveHeaderRenderer')
    || null
  if (topLevel) return topLevel

  const sections = dig(data, 'contents', 'twoColumnBrowseResultsRenderer', 'tabs', 0,
    'tabRenderer', 'content', 'sectionListRenderer', 'contents')
  for (const section of asArray(sections)) {
    const responsive = dig(section, 'musicResponsiveHeaderRenderer')
    if (responsive) return responsive
    const editable = dig(section, 'musicEditablePlaylistDetailHeaderRenderer', 'header')
    const editableHeaderRenderer =
      dig(editable, 'musicResponsiveHeaderRenderer')
      || dig(editable, 'musicDetailHeaderRenderer')
    if (editableHeaderRenderer) return editableHeaderRenderer
  }
  return null
}

function extractHeaderCoverUrl(header: unknown): string {
  if (!header) return ''
  const thumbnail = dig(header, 'thumbnail')
  // lastThumbnailUrl 路径也走升清，避免 header 直取遗漏
  return firstNonBlank(
    extractMusicThumbnailUrl(thumbnail),
    extractMusicThumbnailUrl(dig(header, 'thumbnailRenderer')),
    upgradeYouTubeThumbnailUrl(
      lastThumbnailUrl(dig(thumbnail, 'musicThumbnailRenderer', 'thumbnail', 'thumbnails')),
    ),
    upgradeYouTubeThumbnailUrl(
      lastThumbnailUrl(dig(thumbnail, 'croppedSquareThumbnailRenderer', 'thumbnail', 'thumbnails')),
    ),
    upgradeYouTubeThumbnailUrl(lastThumbnailUrl(dig(thumbnail, 'thumbnails'))),
    // musicResponsiveHeaderRenderer 偶发把图放在 foregroundThumbnail
    extractMusicThumbnailUrl(dig(header, 'foregroundThumbnail')),
    extractMusicThumbnailUrl(dig(header, 'background')),
  )
}

/** 后端分页没展开完整（中途失败或达到页数上限），对齐 Android fullyLoaded 的反义 */
export function isYouTubePlaylistIncomplete(data: unknown): boolean {
  return dig(data, '_neriContinuationIncomplete') === true
}

/**
 * 歌单确实被清空：分页已翻完、页头在且没声明曲目数、也一首都没解析出来。
 * 页头缺失或声明了曲目却解析不出时更像响应残缺，不能据此覆盖缓存（对齐 Android declaredTrackCount 判定）
 */
export function isYouTubePlaylistConfirmedEmpty(data: unknown): boolean {
  return !isYouTubePlaylistIncomplete(data) && !!findPlaylistHeaderRenderer(data) && parseYouTubePlaylistTrackCount(data) === 0
}

/// 歌单首屏能确定的曲目数：页头声明的数量优先；没有声明时只有整张歌单都已加载才数行数，
/// 否则返回 0 表示未知（对齐 Android parsePlaylistTrackCount）
export function parseYouTubePlaylistTrackCount(data: unknown): number {
  const header = findPlaylistHeaderRenderer(data)
  const declared = parseTrackCount(extractText(dig(header, 'secondSubtitle')) || extractText(dig(header, 'subtitle')))
  if (declared > 0) return declared
  return isYouTubePlaylistIncomplete(data) ? 0 : parseYouTubePlaylistTracks(data).length
}

export function parseYouTubePlaylistMeta(data: unknown): YoutubePlaylistMeta {
  const header = findPlaylistHeaderRenderer(data)

  const playlistName = extractText(dig(header, 'title'))
  const subtitle = extractText(dig(header, 'subtitle')) || extractText(dig(header, 'secondSubtitle'))
  const coverUrl = extractHeaderCoverUrl(header)

  return {
    playlistName,
    subtitle,
    coverUrl,
  }
}
