import { defineStore } from 'pinia'
import { ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { createLogger } from '@/utils/logger'

const log = createLogger('explore-search')

export type ExplorePlatform = 'netease' | 'bilibili' | 'youtube' | 'link'
export type ExploreKind = 'songs' | 'playlists' | 'artists' | 'videos' | 'creators'

/// 对齐 Android：网易云可搜歌曲/歌单/歌手，YouTube Music 与 B 站可搜歌曲/视频/创作者
export const EXPLORE_KINDS: Record<Exclude<ExplorePlatform, 'link'>, ExploreKind[]> = {
  netease: ['songs', 'playlists', 'artists'],
  youtube: ['songs', 'videos', 'creators'],
  bilibili: ['songs', 'videos', 'creators'],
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
}

// 后端会丢掉无效条目，整页都被丢掉时后面仍可能有结果；连续空页设上限，防止服务端一直声称还有
const MAX_EMPTY_PAGES = 3

export const useExploreSearchStore = defineStore('exploreSearch', () => {
  const items = ref<ExploreItem[]>([])
  const isSearching = ref(false)
  const isLoadingMore = ref(false)
  const hasMore = ref(false)
  const error = ref<string | null>(null)
  let page = 1
  let context = ''
  // 只有最近一次请求能写回：慢的旧关键词、旧平台或旧分类响应直接丢弃
  let requestSeq = 0

  function keyOf(platform: ExplorePlatform, kind: ExploreKind, query: string) {
    return `${platform}|${kind}|${query.trim()}`
  }

  /** 从 first 页起取到第一页有条目的结果；期间被新请求取代时返回 null */
  async function fetchFilledPage(platform: ExplorePlatform, kind: ExploreKind, query: string, first: number, requestId: number) {
    for (let current = first; ; current++) {
      const result = await invoke<ExplorePage>('explore_search', { platform, kind, query, page: current })
      if (requestId !== requestSeq) return null
      const exhausted = result.items.length === 0 && current - first + 1 >= MAX_EMPTY_PAGES
      if (result.items.length > 0 || !result.has_more || exhausted) {
        return { page: current, items: result.items, hasMore: result.has_more && result.items.length > 0 }
      }
    }
  }

  async function search(platform: ExplorePlatform, kind: ExploreKind, query: string) {
    const requestId = ++requestSeq
    const trimmed = query.trim()
    context = keyOf(platform, kind, trimmed)
    page = 1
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
      const result = await fetchFilledPage(platform, kind, trimmed, 1, requestId)
      if (!result) return
      page = result.page
      items.value = result.items
      hasMore.value = result.hasMore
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
      const result = await fetchFilledPage(platform, kind, query.trim(), page + 1, requestId)
      if (!result) return
      page = result.page
      const seen = new Set(items.value.map(identity))
      items.value = [...items.value, ...result.items.filter(item => !seen.has(identity(item)))]
      hasMore.value = result.hasMore
    } catch (e) {
      if (requestId !== requestSeq) return
      log.warn('Explore load more failed:', e)
      hasMore.value = false
    } finally {
      if (requestId === requestSeq) isLoadingMore.value = false
    }
  }

  function clear() {
    requestSeq++
    items.value = []
    error.value = null
    hasMore.value = false
    isSearching.value = false
    isLoadingMore.value = false
    context = ''
  }

  return { items, isSearching, isLoadingMore, hasMore, error, search, loadMore, clear }
})

function identity(item: ExploreItem): string {
  if (item.kind === 'song') return `song:${item.id}`
  if (item.kind === 'notice') return `notice:${item.reason}`
  return `${item.kind}:${item.platform}:${item.id}`
}
