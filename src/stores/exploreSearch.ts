import { defineStore } from 'pinia'
import { ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { createLogger } from '@/utils/logger'

const log = createLogger('explore-search')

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

const YOUTUBE_MAX_EMPTY_PAGES = 3

export const useExploreSearchStore = defineStore('exploreSearch', () => {
  const items = ref<ExploreItem[]>([])
  const isSearching = ref(false)
  const isLoadingMore = ref(false)
  const hasMore = ref(false)
  const error = ref<string | null>(null)
  let page = 1
  let cursor: string | undefined
  let context = ''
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
      if (platform === 'link') {
        const item = await invoke<ExploreItem>('resolve_share_link', { text: trimmed })
        if (requestId !== requestSeq) return
        items.value = [item]
        return
      }
      const result = await invoke<ExplorePage>('explore_search', { platform, kind, query: trimmed, page: 1 })
      if (requestId !== requestSeq) return
      items.value = result.items
      hasMore.value = result.has_more
      cursor = result.cursor
      if (platform === 'youtube' && result.has_more && result.items.length === 0) {
        await appendNextPages(platform, kind, trimmed, requestId, 1)
      }
    } catch (e) {
      if (requestId !== requestSeq) return
      log.error('Explore search failed:', e)
      items.value = []
      error.value = String(e)
    } finally {
      if (requestId === requestSeq) isSearching.value = false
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

  /// 网易云、B 站按页码，空页就算到头；YouTube 只看游标（对齐 Android：hasMore 只看 next），
  /// 隐藏露骨内容或 MV 后整页可能被滤空，空页推不走滚动哨兵，得接着翻，连续空页到上限才停
  async function appendNextPages(
    platform: ExplorePlatform, kind: ExploreKind, query: string, requestId: number, emptyPages: number,
  ) {
    for (;;) {
      const result = await invoke<ExplorePage>('explore_search', {
        platform, kind, query, page: page + 1, ...(cursor ? { cursor } : {}),
      })
      if (requestId !== requestSeq) return
      page += 1
      cursor = result.cursor
      const seen = new Set(items.value.map(identity))
      const fresh = result.items.filter(item => !seen.has(identity(item)))
      items.value = [...items.value, ...fresh]
      if (platform !== 'youtube') {
        hasMore.value = result.has_more && result.items.length > 0
        return
      }
      if (fresh.length === 0) emptyPages += 1
      hasMore.value = result.has_more && emptyPages < YOUTUBE_MAX_EMPTY_PAGES
      if (fresh.length > 0 || !hasMore.value) return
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

function identity(item: ExploreItem): string {
  if (item.kind === 'song') return `song:${item.id}`
  if (item.kind === 'notice') return `notice:${item.reason}`
  return `${item.kind}:${item.platform}:${item.id}`
}
