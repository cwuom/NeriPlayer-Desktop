import { defineStore } from 'pinia'
import { ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { hasHook } from '@/modules/mods/hooks'
import { createLogger } from '@/utils/logger'

const log = createLogger('explore-search')

/** 有模组要改搜索时才用得到，没有模组的人不必装载 */
const modLists = () => import('@/stores/mods/app/lists')

export type ExplorePlatform = 'netease' | 'bilibili' | 'youtube' | 'link'
export type ExploreKind =
  | 'songs' | 'playlists' | 'artists' | 'videos' | 'creators'
  | 'albums' | 'featured_playlists' | 'community_playlists'

/// 对齐 Android：网易云可搜歌曲/歌单/歌手，YouTube Music 可搜歌曲/视频/专辑/精选歌单/社区歌单/创作者，B 站可搜歌曲/视频/创作者
export const EXPLORE_KINDS: Record<Exclude<ExplorePlatform, 'link'>, ExploreKind[]> = {
  netease: ['songs', 'playlists', 'artists'],
  youtube: ['songs', 'videos', 'albums', 'featured_playlists', 'community_playlists', 'creators'],
  bilibili: ['songs', 'videos', 'creators'],
}

/// 隐藏 MV 时 YouTube 不再提供视频分类，选着它时退回歌曲（对齐 Android ExploreScreen / updateYouTubeBrowseContext）
export function exploreKindsFor(platform: Exclude<ExplorePlatform, 'link'>, hideYouTubeMusicVideos: boolean): ExploreKind[] {
  const kinds = EXPLORE_KINDS[platform]
  return platform === 'youtube' && hideYouTubeMusicVideos ? kinds.filter(kind => kind !== 'videos') : kinds
}

export interface ExploreSong {
  kind: 'song'
  id: string
  title: string
  artist: string
  album: string
  duration_ms: number
  source: string
  cover_url: string | null
}

export interface ExploreCollection {
  kind: 'playlist' | 'artist'
  platform: 'netease' | 'bilibili' | 'youtube'
  id: string
  name: string
  cover_url: string | null
  subtitle: string
  track_count?: number
  /** 仅 B 站创作者搜索结果携带 */
  follower_count?: number
  video_count?: number
  /** B 站合集所属 UP 主 mid：分享链接解析出合集时才有，按合集归档打开 */
  collection_mid?: number
}

export interface ExploreNotice {
  kind: 'notice'
  reason: 'no_link' | 'unsupported' | 'not_found' | string
}

export type ExploreItem = ExploreSong | ExploreCollection | ExploreNotice

interface ExplorePage {
  items: ExploreItem[]
  has_more: boolean
  /** 仅 YouTube：下一页游标，续页时原样交回 */
  cursor?: string
}

// 后端会丢掉无效条目、YouTube 还会按内容偏好过滤，整页都被丢掉时后面仍可能有结果；连续空页设上限，防止服务端一直声称还有
const MAX_EMPTY_PAGES = 3

export const useExploreSearchStore = defineStore('exploreSearch', () => {
  const items = ref<ExploreItem[]>([])
  const isSearching = ref(false)
  const isLoadingMore = ref(false)
  const hasMore = ref(false)
  const error = ref<string | null>(null)
  let page = 1
  let cursor: string | undefined
  let context = ''
  /** 真正拿去搜的文字，模组可以改。界面上和续页核对用的仍是用户输入的 */
  let asked = ''
  // 只有最近一次请求能写回：慢的旧关键词、旧平台或旧分类响应直接丢弃
  let requestSeq = 0

  function keyOf(platform: ExplorePlatform, kind: ExploreKind, query: string) {
    return `${platform}|${kind}|${query.trim()}`
  }

  async function search(platform: ExplorePlatform, kind: ExploreKind, query: string) {
    const requestId = ++requestSeq
    const trimmed = query.trim()
    context = keyOf(platform, kind, trimmed)
    page = 1
    cursor = undefined
    hasMore.value = false
    isLoadingMore.value = false
    if (!trimmed) {
      items.value = []
      error.value = null
      isSearching.value = false
      return
    }
    isSearching.value = true
    error.value = null
    try {
      if (platform === 'link') await resolveLink(trimmed, requestId)
      else await searchFirstPage(platform, kind, trimmed, requestId)
    } catch (e) {
      if (requestId !== requestSeq) return
      log.error('Explore search failed:', e)
      items.value = []
      error.value = String(e)
    } finally {
      if (requestId === requestSeq) isSearching.value = false
    }
  }

  async function resolveLink(text: string, requestId: number) {
    const item = await invoke<ExploreItem>('resolve_share_link', { text })
    if (requestId === requestSeq) items.value = [item]
  }

  async function fetchPage(platform: ExplorePlatform, kind: ExploreKind, query: string, position: { page: number, cursor?: string }) {
    const result = await invoke<ExplorePage>('explore_search', { platform, kind, query: asked, ...position })
    const songs = result.items.filter((item): item is ExploreSong => item.kind === 'song')
    if (!hasHook('search.results') || songs.length < result.items.length) return result
    const { searchedSongs } = await modLists()
    return { ...result, items: [...await searchedSongs(platform, query, songs)] }
  }

  async function searchFirstPage(platform: ExplorePlatform, kind: ExploreKind, query: string, requestId: number) {
    asked = query
    if (hasHook('search.query')) {
      const text = await (await modLists()).searchedText(platform, query)
      if (requestId !== requestSeq) return
      asked = text
    }
    const result = await fetchPage(platform, kind, query, { page: 1 })
    if (requestId !== requestSeq) return
    items.value = result.items
    hasMore.value = result.has_more
    cursor = result.cursor
    // 第一页被滤空但还有下一页时接着翻，否则结果区一片空白，滚动哨兵也触发不了续页
    if (result.has_more && result.items.length === 0) {
      await appendNextPages(platform, kind, query, requestId, 1)
    }
  }

  async function loadMore(platform: ExplorePlatform, kind: ExploreKind, query: string) {
    if (!hasMore.value || isLoadingMore.value || isSearching.value || platform === 'link') return
    if (context !== keyOf(platform, kind, query)) return
    const requestId = requestSeq
    isLoadingMore.value = true
    try {
      await appendNextPages(platform, kind, query.trim(), requestId, 0)
    } catch (e) {
      if (requestId !== requestSeq) return
      log.warn('Explore load more failed:', e)
      hasMore.value = false
    } finally {
      if (requestId === requestSeq) isLoadingMore.value = false
    }
  }

  /// 网易云、B 站按页码，YouTube 只看游标（对齐 Android：hasMore 只看 next）；
  /// 整页可能被滤空，空页推不走滚动哨兵，得接着翻，连续空页到上限才停
  async function appendNextPages(
    platform: ExplorePlatform, kind: ExploreKind, query: string, requestId: number, emptyPages: number,
  ) {
    for (;;) {
      const result = await fetchPage(platform, kind, query, { page: page + 1, ...(cursor ? { cursor } : {}) })
      if (requestId !== requestSeq) return
      page += 1
      cursor = result.cursor
      const seen = new Set(items.value.map(identity))
      const fresh = result.items.filter(item => !seen.has(identity(item)))
      items.value = [...items.value, ...fresh]
      // YouTube 按游标续页，只回已有条目的页也推不动滚动哨兵；页码平台只看这一页是否被后端滤空
      const counted = platform === 'youtube' ? fresh.length : result.items.length
      const step = nextPageStep(result.has_more, counted, emptyPages)
      emptyPages = step.emptyPages
      hasMore.value = step.hasMore
      if (!step.keepPaging) return
    }
  }

  function clear() {
    requestSeq++
    items.value = []
    error.value = null
    hasMore.value = false
    isSearching.value = false
    isLoadingMore.value = false
    cursor = undefined
    context = ''
  }

  return { items, isSearching, isLoadingMore, hasMore, error, search, loadMore, clear }
})

/** 续页的下一步：没有新条目的页记一次空页，空页且服务端还有下一页、空页没到上限时才接着翻 */
export function nextPageStep(serverHasMore: boolean, freshCount: number, emptyPages: number) {
  const empty = freshCount === 0 ? emptyPages + 1 : emptyPages
  const hasMore = serverHasMore && empty < MAX_EMPTY_PAGES
  return { emptyPages: empty, hasMore, keepPaging: freshCount === 0 && hasMore }
}

function identity(item: ExploreItem): string {
  if (item.kind === 'song') return `song:${item.id}`
  if (item.kind === 'notice') return `notice:${item.reason}`
  return `${item.kind}:${item.platform}:${item.id}`
}
