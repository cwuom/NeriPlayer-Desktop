import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import {
  EXPLORE_KINDS, exploreKindsFor, useExploreSearchStore, nextPageStep, type ExploreItem, type ExploreSong,
} from '@/stores/exploreSearch'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { setHookSubscribers } from '@/modules/mods/hooks'
import { createInvokeRouter, deferred, flushPromises } from './storeTestUtils'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('./storeTestUtils').createInvokeRouter> | null,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

function song(id: string): ExploreSong {
  return { kind: 'song', id, title: `title ${id}`, artist: 'a', album: '', duration_ms: 1000, source: 'netease', cover_url: null }
}

function page(items: ExploreItem[], hasMore: boolean) {
  return { items, has_more: hasMore }
}

const ids = (items: ExploreItem[]) => items.map(item => (item.kind === 'notice' ? `notice:${item.reason}` : item.id))

describe('exploreKindsFor', () => {
  // 对齐 Android ExploreScreen：隐藏 MV 时 YouTube 不提供视频分类，B 站的视频分类不受影响
  it('drops only the YouTube video kind when music videos are hidden', () => {
    expect(exploreKindsFor('youtube', false)).toEqual(EXPLORE_KINDS.youtube)
    expect(exploreKindsFor('youtube', true)).toEqual(['songs', 'albums', 'featured_playlists', 'community_playlists', 'creators'])
    expect(exploreKindsFor('bilibili', true)).toEqual(EXPLORE_KINDS.bilibili)
    expect(exploreKindsFor('netease', true)).toEqual(EXPLORE_KINDS.netease)
  })
})

describe('nextPageStep', () => {
  // 有新条目就停下等滚动，滤空的页才自动接着翻，连续 3 个空页或没有下一页时到头
  it('keeps paging only past empty pages while the server has more and the empty-page limit is not reached', () => {
    expect(nextPageStep(true, 2, 1)).toEqual({ emptyPages: 1, hasMore: true, keepPaging: false })
    expect(nextPageStep(true, 0, 0)).toEqual({ emptyPages: 1, hasMore: true, keepPaging: true })
    expect(nextPageStep(true, 0, 1)).toEqual({ emptyPages: 2, hasMore: true, keepPaging: true })
    expect(nextPageStep(true, 0, 2)).toEqual({ emptyPages: 3, hasMore: false, keepPaging: false })
    expect(nextPageStep(false, 0, 0)).toEqual({ emptyPages: 1, hasMore: false, keepPaging: false })
    expect(nextPageStep(false, 3, 0)).toEqual({ emptyPages: 0, hasMore: false, keepPaging: false })
  })
})

describe('exploreSearch store', () => {
  let router: ReturnType<typeof createInvokeRouter>

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    setActivePinia(createPinia())
  })

  describe('search', () => {
    it('trims the query, requests the first page and exposes paging state', async () => {
      router.on('explore_search', () => page([song('1'), song('2')], true))
      const store = useExploreSearchStore()

      const pending = store.search('netease', 'songs', '  hello  ')
      expect(store.isSearching).toBe(true)
      await pending

      expect(router.callsOf('explore_search').map(call => call.args)).toEqual([
        { platform: 'netease', kind: 'songs', query: 'hello', page: 1 },
      ])
      expect(ids(store.items)).toEqual(['1', '2'])
      expect(store.hasMore).toBe(true)
      expect(store.isSearching).toBe(false)
      expect(store.error).toBeNull()
    })

    it('clears results without any request for a blank query', async () => {
      router.on('explore_search', () => page([song('1')], true))
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'first')

      await store.search('netease', 'songs', '   ')

      expect(router.callsOf('explore_search')).toHaveLength(1)
      expect(store.items).toEqual([])
      expect(store.hasMore).toBe(false)
      expect(store.isSearching).toBe(false)
    })

    it('resolves share links through a dedicated command and never pages them', async () => {
      router.on('resolve_share_link', args => ({ kind: 'notice', reason: `resolved:${String(args?.text)}` }))
      const store = useExploreSearchStore()

      await store.search('link', 'songs', ' https://b23.tv/abc ')

      expect(router.callsOf('resolve_share_link').map(call => call.args)).toEqual([{ text: 'https://b23.tv/abc' }])
      expect(ids(store.items)).toEqual(['notice:resolved:https://b23.tv/abc'])
      expect(store.hasMore).toBe(false)

      await store.loadMore('link', 'songs', ' https://b23.tv/abc ')
      expect(router.calls.map(call => call.command)).toEqual(['resolve_share_link'])
    })

    it('drops a share link that resolves after a newer search started', async () => {
      const slow = deferred<unknown>()
      router.on('resolve_share_link', () => slow.promise)
      router.on('explore_search', () => page([song('new')], false))
      const store = useExploreSearchStore()

      const older = store.search('link', 'songs', 'https://b23.tv/old')
      await store.search('netease', 'songs', 'new')
      slow.resolve({ kind: 'notice', reason: 'stale' })
      await older

      expect(ids(store.items)).toEqual(['new'])
      expect(store.isSearching).toBe(false)
    })

    it('replaces stale results with an error message when the request fails', async () => {
      router.on('explore_search', () => page([song('1')], true), () => { throw 'NETWORK_DOWN' })
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'first')

      await store.search('netease', 'songs', 'second')

      expect(store.items).toEqual([])
      expect(store.error).toBe('NETWORK_DOWN')
      expect(store.isSearching).toBe(false)
      expect(store.hasMore).toBe(false)
    })

    it('drops a slower response from an older query', async () => {
      const slow = deferred<unknown>()
      router.on('explore_search', () => slow.promise, () => page([song('new')], false))
      const store = useExploreSearchStore()

      const older = store.search('netease', 'songs', 'old')
      await store.search('youtube', 'videos', 'new')
      slow.resolve(page([song('old')], true))
      await older

      expect(ids(store.items)).toEqual(['new'])
      expect(store.hasMore).toBe(false)
      expect(store.isSearching).toBe(false)
    })

    it('keeps the newer request loading when an older request fails late', async () => {
      const slow = deferred<unknown>()
      const newer = deferred<unknown>()
      router.on('explore_search', () => slow.promise, () => newer.promise)
      const store = useExploreSearchStore()

      const older = store.search('netease', 'songs', 'old')
      const latest = store.search('netease', 'songs', 'new')
      slow.reject('old failed')
      await older

      expect(store.error).toBeNull()
      expect(store.isSearching).toBe(true)

      newer.resolve(page([song('new')], false))
      await latest
      expect(ids(store.items)).toEqual(['new'])
      expect(store.isSearching).toBe(false)
    })

    it('ignores a response that arrives after clear()', async () => {
      const slow = deferred<unknown>()
      router.on('explore_search', () => slow.promise)
      const store = useExploreSearchStore()

      const pending = store.search('netease', 'songs', 'hello')
      store.clear()
      slow.resolve(page([song('1')], true))
      await pending

      expect(store.items).toEqual([])
      expect(store.hasMore).toBe(false)
      expect(store.isSearching).toBe(false)
    })
  })

  describe('loadMore', () => {
    it('appends the next page and skips items that are already listed', async () => {
      router.on('explore_search',
        () => page([song('1'), song('2')], true),
        () => page([song('2'), song('3')], true),
        () => page([song('4')], false))
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      await store.loadMore('netease', 'songs', 'q')
      expect(ids(store.items)).toEqual(['1', '2', '3'])
      expect(store.hasMore).toBe(true)

      await store.loadMore('netease', 'songs', 'q')
      expect(ids(store.items)).toEqual(['1', '2', '3', '4'])
      expect(store.hasMore).toBe(false)
      expect(router.callsOf('explore_search').map(call => call.args?.page)).toEqual([1, 2, 3])
    })

    it('pages bilibili creators by uploader mid, keeping same-name creators apart', async () => {
      const creator = (mid: string): ExploreItem => ({
        kind: 'artist', platform: 'bilibili', id: mid, name: 'Same', cover_url: null, subtitle: '', follower_count: 1,
      })
      router.on('explore_search', () => page([creator('81')], true), () => page([creator('81'), creator('82')], false))
      const store = useExploreSearchStore()
      await store.search('bilibili', 'creators', 'Same')

      await store.loadMore('bilibili', 'creators', 'Same')

      expect(router.callsOf('explore_search').map(call => call.args)).toEqual([
        { platform: 'bilibili', kind: 'creators', query: 'Same', page: 1 },
        { platform: 'bilibili', kind: 'creators', query: 'Same', page: 2 },
      ])
      expect(ids(store.items)).toEqual(['81', '82'])
      expect(store.hasMore).toBe(false)
    })

    it('stops paging when a page comes back empty even if the server claims more', async () => {
      router.on('explore_search', () => page([song('1')], true), () => page([], true))
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      await store.loadMore('netease', 'songs', 'q')

      expect(store.hasMore).toBe(false)
      expect(ids(store.items)).toEqual(['1'])
    })

    it('keeps paging past pages whose results were all filtered out', async () => {
      router.on('explore_search', () => page([song('1')], true), () => page([], true), () => page([song('3')], true))
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      await store.loadMore('netease', 'songs', 'q')
      expect(ids(store.items)).toEqual(['1', '3'])
      expect(store.hasMore).toBe(true)

      router.set('explore_search', () => page([song('4')], false))
      await store.loadMore('netease', 'songs', 'q')
      expect(router.callsOf('explore_search').map(call => call.args?.page)).toEqual([1, 2, 3, 4])
      expect(ids(store.items)).toEqual(['1', '3', '4'])
    })

    it('a first page filtered down to nothing still reaches the results behind it', async () => {
      router.on('explore_search', () => page([], true), () => page([song('2')], true))
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      expect(ids(store.items)).toEqual(['2'])
      expect(store.hasMore).toBe(true)
      await store.loadMore('netease', 'songs', 'q')
      expect(router.callsOf('explore_search').map(call => call.args?.page)).toEqual([1, 2, 3])
    })

    it('gives up after a bounded run of empty pages', async () => {
      router.on('explore_search', () => page([], true))
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      expect(store.items).toEqual([])
      expect(store.hasMore).toBe(false)
      expect(router.callsOf('explore_search')).toHaveLength(3)
    })

    it('does nothing for a different query, platform or kind than the current results', async () => {
      router.on('explore_search', () => page([song('1')], true))
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      await store.loadMore('netease', 'songs', 'other')
      await store.loadMore('youtube', 'songs', 'q')
      await store.loadMore('netease', 'playlists', 'q')

      expect(router.callsOf('explore_search')).toHaveLength(1)
    })

    it('does not start a second page request while one is in flight', async () => {
      const more = deferred<unknown>()
      router.on('explore_search', () => page([song('1')], true), () => more.promise)
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      const first = store.loadMore('netease', 'songs', 'q')
      expect(store.isLoadingMore).toBe(true)
      await store.loadMore('netease', 'songs', 'q')
      more.resolve(page([song('2')], false))
      await first

      expect(router.callsOf('explore_search')).toHaveLength(2)
      expect(store.isLoadingMore).toBe(false)
    })

    it('discards a next page that returns after a new search started', async () => {
      const more = deferred<unknown>()
      const fresh = deferred<unknown>()
      router.on('explore_search', () => page([song('1')], true), () => more.promise, () => fresh.promise)
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      const loading = store.loadMore('netease', 'songs', 'q')
      const searching = store.search('netease', 'songs', 'q2')
      more.resolve(page([song('stale')], false))
      await loading
      expect(store.items.map(item => (item.kind === 'song' ? item.id : ''))).not.toContain('stale')
      expect(store.isLoadingMore).toBe(false)

      fresh.resolve(page([song('a')], true))
      await searching
      expect(ids(store.items)).toEqual(['a'])
      expect(store.hasMore).toBe(true)
    })

    it('pages YouTube by handing back the opaque cursor of the previous page', async () => {
      const ytSong = (id: string): ExploreSong => ({ ...song(id), source: 'youtube' })
      router.on('explore_search',
        () => ({ ...page([ytSong('1')], true), cursor: 'cursor-2' }),
        () => ({ ...page([ytSong('2')], true), cursor: 'cursor-3' }),
        () => page([ytSong('3')], false))
      const store = useExploreSearchStore()
      await store.search('youtube', 'albums', 'q')

      await store.loadMore('youtube', 'albums', 'q')
      await store.loadMore('youtube', 'albums', 'q')

      expect(router.callsOf('explore_search').map(call => call.args)).toEqual([
        { platform: 'youtube', kind: 'albums', query: 'q', page: 1 },
        { platform: 'youtube', kind: 'albums', query: 'q', page: 2, cursor: 'cursor-2' },
        { platform: 'youtube', kind: 'albums', query: 'q', page: 3, cursor: 'cursor-3' },
      ])
      expect(ids(store.items)).toEqual(['1', '2', '3'])
      expect(store.hasMore).toBe(false)
    })

    // 对齐 Android ExploreViewModel：YouTube 只按游标判断还有没有下一页，过滤滤空的页不能把翻页停掉
    it('keeps paging YouTube past pages emptied by the content filter', async () => {
      const ytSong = (id: string): ExploreSong => ({ ...song(id), source: 'youtube' })
      router.on('explore_search',
        () => ({ ...page([ytSong('1')], true), cursor: 'cursor-2' }),
        () => ({ ...page([], true), cursor: 'cursor-3' }),
        () => ({ ...page([ytSong('1')], true), cursor: 'cursor-4' }),
        () => ({ ...page([ytSong('2')], true), cursor: 'cursor-5' }))
      const store = useExploreSearchStore()
      await store.search('youtube', 'songs', 'q')

      await store.loadMore('youtube', 'songs', 'q')

      expect(router.callsOf('explore_search').map(call => call.args?.cursor)).toEqual([
        undefined, 'cursor-2', 'cursor-3', 'cursor-4',
      ])
      expect(ids(store.items)).toEqual(['1', '2'])
      expect(store.hasMore).toBe(true)
      expect(store.isLoadingMore).toBe(false)
    })

    it('stops YouTube paging after a run of empty pages or at the last cursor', async () => {
      const ytSong = (id: string): ExploreSong => ({ ...song(id), source: 'youtube' })
      router.on('explore_search',
        () => ({ ...page([ytSong('1')], true), cursor: 'c' }),
        () => ({ ...page([], true), cursor: 'c' }))
      const store = useExploreSearchStore()
      await store.search('youtube', 'songs', 'q')

      await store.loadMore('youtube', 'songs', 'q')

      expect(router.callsOf('explore_search')).toHaveLength(4)
      expect(store.hasMore).toBe(false)
      expect(ids(store.items)).toEqual(['1'])

      router.set('explore_search', () => ({ ...page([], false) }))
      await store.search('youtube', 'albums', 'q')
      expect(store.hasMore).toBe(false)
      expect(router.callsOf('explore_search')).toHaveLength(5)
    })

    it('fills an empty first YouTube page from the next cursor instead of showing no results', async () => {
      const ytSong = (id: string): ExploreSong => ({ ...song(id), source: 'youtube' })
      router.on('explore_search',
        () => ({ ...page([], true), cursor: 'cursor-2' }),
        () => ({ ...page([ytSong('2')], false) }))
      const store = useExploreSearchStore()

      await store.search('youtube', 'songs', 'q')

      expect(router.callsOf('explore_search').map(call => call.args)).toEqual([
        { platform: 'youtube', kind: 'songs', query: 'q', page: 1 },
        { platform: 'youtube', kind: 'songs', query: 'q', page: 2, cursor: 'cursor-2' },
      ])
      expect(ids(store.items)).toEqual(['2'])
      expect(store.hasMore).toBe(false)
      expect(store.isSearching).toBe(false)
    })

    it('does not carry a YouTube cursor over to a new search', async () => {
      router.on('explore_search',
        () => ({ ...page([song('old')], true), cursor: 'old-cursor' }),
        () => page([song('new')], true),
        () => page([song('more')], false))
      const store = useExploreSearchStore()
      await store.search('youtube', 'songs', 'old')
      await store.search('netease', 'songs', 'new')

      await store.loadMore('netease', 'songs', 'new')

      const last = router.callsOf('explore_search').at(-1)?.args
      expect(last).toEqual({ platform: 'netease', kind: 'songs', query: 'new', page: 2 })
      expect(last && 'cursor' in last).toBe(false)
    })

    it('stops paging after a failed next page but keeps what is already shown', async () => {
      router.on('explore_search', () => page([song('1')], true), () => { throw new Error('timeout') })
      const store = useExploreSearchStore()
      await store.search('netease', 'songs', 'q')

      await store.loadMore('netease', 'songs', 'q')
      await flushPromises()

      expect(ids(store.items)).toEqual(['1'])
      expect(store.hasMore).toBe(false)
      expect(store.isLoadingMore).toBe(false)
      expect(store.error).toBeNull()
    })
  })
})

describe('searching with a mod', () => {
  it('searches for the words the mod wrote and shows the songs in its order', async () => {
    setActivePinia(createPinia())
    const invoke = createInvokeRouter()
    mocks.router = invoke
    setHookSubscribers(() => [modOf({ allowed: ['search.modify'], contributions: { hooks: ['search.query', 'search.results'] } as never })])
    invoke.on('explore_search', () => page([song('netease:1'), song('netease:2')], false))
    invoke.on('mod_call', (args) => {
      if (args?.method === 'search.query') return JSON.stringify({ query: '改过的词' })
      const { query, items } = JSON.parse(args?.input as string) as { query: string, items: unknown[] }
      expect(query).toBe('原来的词')
      return JSON.stringify({ items: items.reverse() })
    })
    const store = useExploreSearchStore()
    await store.search('netease', 'songs', '原来的词')
    setHookSubscribers(() => [])
    expect(invoke.callsOf('explore_search')[0].args).toMatchObject({ query: '改过的词' })
    expect(ids(store.items)).toEqual(['netease:2', 'netease:1'])
  })
})
