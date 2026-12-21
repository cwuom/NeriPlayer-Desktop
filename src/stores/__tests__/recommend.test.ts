import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { YOUTUBE_TRACK_COUNT_RESOLVE_LIMIT, claimHomeFeedCursor, useRecommendStore, type PlaylistInfo } from '@/stores/recommend'
import { useSettingsStore } from '@/stores/settings'
import type { YoutubeHomeCursor } from '@/modules/youtube/youtubeHomePaging'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import { createInvokeRouter, deferred, flushPromises } from './storeTestUtils'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('./storeTestUtils').createInvokeRouter> | null,
  toasts: [] as string[],
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/toast', () => ({
  useToastStore: () => ({
    show: (text: string, type = 'info') => { mocks.toasts.push(`${type}:${text}`) },
    success: (text: string) => { mocks.toasts.push(`success:${text}`) },
    error: (text: string) => { mocks.toasts.push(`error:${text}`) },
  }),
}))

const CACHE_KEY = 'neri:recommend:cache'

/** 资料库 grid：subtitle 为空表示副标题里没有曲目数 */
function youtubeLibraryResponse(items: Array<{ id: string; subtitle: string }>) {
  return {
    contents: { singleColumnBrowseResultsRenderer: { tabs: [{ tabRenderer: { content: { sectionListRenderer: { contents: [{
      gridRenderer: {
        items: items.map(item => ({
          musicTwoRowItemRenderer: {
            title: { runs: [{ text: `Name ${item.id}` }] },
            subtitle: { runs: [{ text: item.subtitle }] },
            navigationEndpoint: { browseEndpoint: { browseId: item.id } },
          },
        })),
      },
    }] } } } }] } },
  }
}

/** 歌单详情首屏：页头 secondSubtitle 声明曲目数 */
function youtubeDetailWithCount(text: string) {
  return {
    contents: { twoColumnBrowseResultsRenderer: { tabs: [{ tabRenderer: { content: { sectionListRenderer: { contents: [{
      musicResponsiveHeaderRenderer: { title: { runs: [{ text: 'Detail' }] }, secondSubtitle: { runs: [{ text: text }] } },
    }] } } } }] } },
  }
}

function neteasePlaylistResponse(...names: string[]) {
  return {
    playlist: names.map((name, index) => ({
      id: index + 1, name, coverImgUrl: `https://p1.music.126.net/${name}.jpg`, trackCount: 10 + index,
      creator: { nickname: 'me' },
    })),
  }
}

describe('claimHomeFeedCursor', () => {
  const cursor = (token: string, shelfKey?: string): YoutubeHomeCursor => ({
    token, locale: { hl: 'ja', gl: 'JP' }, visitedTokens: [], pendingShelves: [], nextShelfIndex: 0,
    ...(shelfKey ? { activeShelf: { key: shelfKey, title: 'Shelf', token, visitedTokens: [token] } } : {}),
  })

  it('claims each page or shelf request once and stops on missing tokens', () => {
    const requested = new Set<string>()
    const page2 = cursor('page2')
    expect(claimHomeFeedCursor(null, requested)).toBeNull()
    expect(claimHomeFeedCursor(cursor(''), requested)).toBeNull()
    expect(claimHomeFeedCursor(page2, requested)).toBe(page2)
    expect(claimHomeFeedCursor(cursor('page2'), requested)).toBeNull()
    // 同一个 token 作货架续页时是另一个请求
    const shelfPage = cursor('page2', 'shelf-0')
    expect(claimHomeFeedCursor(shelfPage, requested)).toBe(shelfPage)
    expect(requested.size).toBe(2)
  })
})

describe('recommend store', () => {
  let router: ReturnType<typeof createInvokeRouter>
  let storage: MemoryStorage

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    mocks.toasts = []
    storage = new MemoryStorage()
    vi.stubGlobal('localStorage', storage)
    setActivePinia(createPinia())
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('maps recommended playlists from the raw NetEase response and caches them', async () => {
    router.on('get_recommended_playlists', () => ({
      result: [
        { id: 7, name: 'Daily', picUrl: 'http://p1.music.126.net/a.jpg', trackCount: 30, copywriter: 'for you' },
        { id: '8', name: 'No count' },
      ],
    }))
    const recommend = useRecommendStore()

    await recommend.fetchRecommendedPlaylists()

    expect(recommend.recommendedPlaylists).toEqual([
      { id: 7, name: 'Daily', coverUrl: 'https://p1.music.126.net/a.jpg?param=300y300', trackCount: 30, description: 'for you' },
      { id: '8', name: 'No count', coverUrl: '', trackCount: 0, description: '' },
    ])
    expect(JSON.parse(storage.getItem(CACHE_KEY) ?? '{}').recommendedPlaylists).toHaveLength(2)
    expect(recommend.isLoading).toBe(false)
  })

  it('keeps the error text when recommendations fail', async () => {
    router.on('get_recommended_playlists', () => { throw 'NETEASE_RISK_CONTROL' })
    const recommend = useRecommendStore()

    await recommend.fetchRecommendedPlaylists()

    expect(recommend.error).toBe('NETEASE_RISK_CONTROL')
    expect(recommend.recommendedPlaylists).toEqual([])
  })

  describe('cloud playlists', () => {
    it('maps Bilibili folders and backfills covers only for non-empty folders', async () => {
      router.on('get_user_playlists', () => ({
        data: {
          list: [
            { id: 1, title: 'Has cover', cover: 'https://i0.hdslb.com/a.jpg', media_count: 3 },
            { id: 2, title: 'Needs cover', media_count: 5 },
            { id: 3, title: 'Empty', media_count: 0 },
          ],
        },
      }))
      router.on('get_bili_fav_folder_info', args => ({ data: { cover: `https://i0.hdslb.com/folder-${String(args?.mediaId)}.jpg` } }))
      const recommend = useRecommendStore()

      await recommend.fetchUserPlaylists('bilibili')

      expect(recommend.userPlaylists.bilibili).toEqual<PlaylistInfo[]>([
        { id: 1, name: 'Has cover', coverUrl: 'https://i0.hdslb.com/a.jpg', trackCount: 3, kind: 'CREATED_FAVORITE' },
        { id: 2, name: 'Needs cover', coverUrl: 'https://i0.hdslb.com/folder-2.jpg', trackCount: 5, kind: 'CREATED_FAVORITE' },
        { id: 3, name: 'Empty', coverUrl: '', trackCount: 0, kind: 'CREATED_FAVORITE' },
      ])
      expect(router.callsOf('get_bili_fav_folder_info').map(call => call.args)).toEqual([{ mediaId: 2 }])
      expect(recommend.userPlaylistsStatus.bilibili).toEqual({ loading: false, error: null })
    })

    it('keeps subscribed Bilibili folders and collections without backfilling collection covers', async () => {
      router.on('get_user_playlists', () => ({
        data: {
          list: [{ id: 1, title: 'Mine', cover: 'https://i0.hdslb.com/a.jpg', media_count: 3 }],
          collected: [
            { id: 20, title: 'Subscribed', media_count: 4, mid: 77, upper: { mid: 77, name: 'UP' } },
            { id: 30, title: 'Season', media_count: 9, type: 21, upper: { mid: 88, name: 'Maker' } },
            { id: 40, title: 'Gone', media_count: 2, state: 1 },
          ],
        },
      }))
      router.on('get_bili_fav_folder_info', args => ({ data: { cover: `https://i0.hdslb.com/folder-${String(args?.mediaId)}.jpg` } }))
      const recommend = useRecommendStore()

      await recommend.fetchUserPlaylists('bilibili')

      expect(recommend.userPlaylists.bilibili).toEqual<PlaylistInfo[]>([
        { id: 1, name: 'Mine', coverUrl: 'https://i0.hdslb.com/a.jpg', trackCount: 3, kind: 'CREATED_FAVORITE' },
        { id: 20, name: 'Subscribed', coverUrl: 'https://i0.hdslb.com/folder-20.jpg', trackCount: 4, kind: 'COLLECTED_FAVORITE', mid: '77', uploader: 'UP' },
        { id: 30, name: 'Season', coverUrl: '', trackCount: 9, kind: 'COLLECTION', mid: '88', uploader: 'Maker' },
      ])
      expect(router.callsOf('get_bili_fav_folder_info').map(call => call.args)).toEqual([{ mediaId: 20 }])
    })

    it('keeps cached subscriptions when the subscribed list could not be fetched', async () => {
      const subscribed = { id: 30, title: 'Season', media_count: 9, type: 21, upper: { mid: 88, name: 'Maker' } }
      router.on(
        'get_user_playlists',
        () => ({ data: { list: [{ id: 1, title: 'Mine', cover: 'c', media_count: 3 }], collected: [subscribed] } }),
        () => ({ data: { list: [{ id: 1, title: 'Mine v2', cover: 'c', media_count: 4 }] } }),
      )
      const recommend = useRecommendStore()
      await recommend.fetchUserPlaylists('bilibili')
      await recommend.fetchUserPlaylists('bilibili')

      expect(recommend.userPlaylists.bilibili?.map(p => [p.name, p.kind])).toEqual([
        ['Mine v2', 'CREATED_FAVORITE'],
        ['Season', 'COLLECTION'],
      ])
    })

    it('shares one request between concurrent callers', async () => {
      const response = deferred<unknown>()
      router.on('get_user_playlists', () => response.promise)
      const recommend = useRecommendStore()

      const first = recommend.fetchUserPlaylists('netease')
      const second = recommend.ensureUserPlaylists('netease')
      expect(recommend.userPlaylistsStatus.netease).toEqual({ loading: true, error: null })
      response.resolve(neteasePlaylistResponse('Mix'))
      await Promise.all([first, second])

      expect(router.callsOf('get_user_playlists')).toHaveLength(1)
      expect(recommend.userPlaylists.netease?.map(playlist => playlist.name)).toEqual(['Mix'])
      expect(recommend.userPlaylists.netease?.[0]).toMatchObject({ creator: 'me', trackCount: 10 })
    })

    it('discards a response that belongs to the account before a login change', async () => {
      const oldAccount = deferred<unknown>()
      router.on('get_user_playlists', () => oldAccount.promise)
      const recommend = useRecommendStore()

      const pending = recommend.fetchUserPlaylists('netease')
      recommend.invalidatePlatform('netease')
      oldAccount.resolve(neteasePlaylistResponse('Previous account'))
      await pending

      expect(recommend.userPlaylists.netease).toBeUndefined()
      expect(recommend.userPlaylistsStatus.netease).toBeUndefined()
    })

    it('keeps cached YouTube playlists when a later library page failed', async () => {
      const all = [{ id: 'VLa', subtitle: '3 songs' }, { id: 'VLb', subtitle: '4 songs' }]
      const firstPage = youtubeLibraryResponse([{ id: 'VLa', subtitle: '5 songs' }])
      router.on(
        'get_user_playlists',
        () => youtubeLibraryResponse(all),
        () => ({ ...firstPage, _neriContinuationIncomplete: true }),
        () => firstPage,
      )
      const recommend = useRecommendStore()
      const shown = () => recommend.userPlaylists.youtube?.map(playlist => [playlist.id, playlist.trackCount])

      await recommend.fetchUserPlaylists('youtube')
      await recommend.fetchUserPlaylists('youtube')
      expect(shown()).toEqual([['VLa', 5], ['VLb', 4]])

      // 完整的结果里没有了，就是真的删掉了
      await recommend.fetchUserPlaylists('youtube')
      expect(shown()).toEqual([['VLa', 5]])
    })

    it('looks up missing YouTube track counts one page at a time for the first playlists only', async () => {
      const ids = Array.from({ length: YOUTUBE_TRACK_COUNT_RESOLVE_LIMIT + 2 }, (_, index) => `VL${index}`)
      router.on('get_user_playlists', () => youtubeLibraryResponse(ids.map((id, index) => ({
        id, subtitle: index === 1 ? 'Playlist • 7 songs' : 'Playlist • 2024',
      }))))
      router.on('get_youtube_playlist_detail', args => {
        if (args?.browseId === 'VL2') throw 'network down'
        return youtubeDetailWithCount(`${String(args?.browseId).slice(2)}0 songs`)
      })
      const recommend = useRecommendStore()

      await recommend.fetchUserPlaylists('youtube')

      const lookups = router.callsOf('get_youtube_playlist_detail').map(call => call.args)
      // 第 2 个副标题已有数量，前 8 个之外的不补查
      expect(lookups).toEqual(ids.slice(0, YOUTUBE_TRACK_COUNT_RESOLVE_LIMIT).filter(id => id !== 'VL1')
        .map(browseId => ({ browseId, maxPages: 1 })))
      expect(recommend.userPlaylists.youtube?.map(playlist => playlist.trackCount))
        .toEqual([0, 7, 0, 30, 40, 50, 60, 70, 0, 0])
    })

    it('stops looking up YouTube track counts once the account changed', async () => {
      router.on('get_user_playlists', () => youtubeLibraryResponse([{ id: 'VLa', subtitle: '' }, { id: 'VLb', subtitle: '' }]))
      const lookup = deferred<unknown>()
      router.on('get_youtube_playlist_detail', () => lookup.promise)
      const recommend = useRecommendStore()

      const pending = recommend.fetchUserPlaylists('youtube')
      await flushPromises()
      recommend.invalidatePlatform('youtube')
      lookup.resolve(youtubeDetailWithCount('3 songs'))
      await pending

      expect(router.callsOf('get_youtube_playlist_detail')).toHaveLength(1)
      expect(recommend.userPlaylists.youtube).toBeUndefined()
    })

    it('keeps cached playlists on failure and only toasts when the page has nothing to show', async () => {
      storage.setItem(CACHE_KEY, JSON.stringify({ userPlaylists: { netease: [{ id: 1, name: 'Cached', coverUrl: '', trackCount: 1 }] } }))
      router.on('get_user_playlists', () => { throw 'timeout' })
      const recommend = useRecommendStore()

      await recommend.fetchUserPlaylists('netease')
      expect(recommend.userPlaylists.netease?.map(playlist => playlist.name)).toEqual(['Cached'])
      expect(recommend.userPlaylistsStatus.netease).toEqual({ loading: false, error: 'timeout' })
      expect(mocks.toasts).toEqual([])

      await recommend.fetchUserPlaylists('youtube', { quiet: true })
      expect(mocks.toasts).toEqual([])

      await recommend.fetchUserPlaylists('youtube')
      expect(mocks.toasts).toEqual(['error:timeout'])
    })

    it('revalidates a cached list once per launch', async () => {
      storage.setItem(CACHE_KEY, JSON.stringify({ userPlaylists: { netease: [{ id: 1, name: 'Cached', coverUrl: '', trackCount: 1 }] } }))
      router.on('get_user_playlists', () => neteasePlaylistResponse('Fresh'))
      const recommend = useRecommendStore()
      expect(recommend.userPlaylists.netease?.[0].name).toBe('Cached')

      await recommend.ensureUserPlaylists('netease')
      await recommend.ensureUserPlaylists('netease')

      expect(router.callsOf('get_user_playlists')).toHaveLength(1)
      expect(recommend.userPlaylists.netease?.[0].name).toBe('Fresh')
    })

    it('maps saved NetEase albums with joined artist names', async () => {
      router.on('get_user_stared_albums', () => ({
        data: [{ id: 5, name: 'Album', picUrl: 'https://p1.music.126.net/x.jpg', artists: [{ name: 'A' }, { name: 'B' }], size: 12 }],
      }))
      const recommend = useRecommendStore()

      await recommend.fetchUserAlbums()

      expect(recommend.userAlbums).toEqual([
        { id: 5, name: 'Album', coverUrl: 'https://p1.music.126.net/x.jpg?param=300y300', artist: 'A, B', trackCount: 12 },
      ])
    })
  })

  describe('liked songs', () => {
    it('keeps only numeric ids from the like list', async () => {
      router.on('get_liked_song_ids', () => ({ ids: [1, '2', 3, null] }))
      const recommend = useRecommendStore()

      await recommend.fetchLikedSongIds()

      expect([...recommend.likedSongIds]).toEqual([1, 3])
    })

    it('updates the liked set only when NetEase confirms with code 200', async () => {
      router.on('like_song',
        () => ({ code: 200 }),
        () => ({ code: 301 }),
        () => { throw 'offline' })
      const recommend = useRecommendStore()

      await expect(recommend.toggleLikeSong(9, true)).resolves.toBe(true)
      await expect(recommend.toggleLikeSong(9, false)).resolves.toBe(false)
      await expect(recommend.toggleLikeSong(9, false)).resolves.toBe(false)

      expect(recommend.likedSongIds.has(9)).toBe(true)
      expect(router.callsOf('like_song').map(call => call.args)).toEqual([
        { songId: 9, like: true }, { songId: 9, like: false }, { songId: 9, like: false },
      ])
    })
  })

  describe('YouTube home feed', () => {
    it('drops a feed that finishes after the YouTube account changed', async () => {
      const feed = deferred<unknown>()
      router.on('get_home_feed', () => feed.promise)
      const recommend = useRecommendStore()

      const pending = recommend.fetchHomeFeed()
      expect(recommend.homeFeedLoading).toBe(true)
      recommend.invalidatePlatform('youtube')
      expect(recommend.homeFeedLoading).toBe(false)
      feed.resolve({
        contents: { sectionListRenderer: { contents: [{ musicCarouselShelfRenderer: {
          header: { musicCarouselShelfBasicHeaderRenderer: { title: { runs: [{ text: 'Old account' }] } } },
          contents: [{ musicTwoRowItemRenderer: { title: { runs: [{ text: 'Song' }] } } }],
        } }] } },
      })
      await pending
      await flushPromises()

      expect(recommend.homeFeedShelves).toEqual([])
      expect(recommend.isLoading).toBe(false)
    })

    const continuationItem = (token: string) => ({ continuationItemRenderer: { continuationEndpoint: { continuationCommand: { token } } } })
    const song = (videoId: string) => ({ musicTwoRowItemRenderer: { title: { runs: [{ text: videoId }] }, navigationEndpoint: { watchEndpoint: { videoId } } } })
    const carousel = (title: string, ...contents: unknown[]) => ({ musicCarouselShelfRenderer: {
      header: { musicCarouselShelfBasicHeaderRenderer: { title: { runs: [{ text: title }] } } }, contents,
    } })
    const firstPage = (...sections: unknown[]) => ({ data: { contents: { sectionListRenderer: { contents: sections } } }, locale: { hl: 'ja', gl: 'JP' } })
    const appended = (...items: unknown[]) => ({ data: { onResponseReceivedActions: [{ appendContinuationItemsAction: { continuationItems: items } }] }, locale: { hl: 'ja', gl: 'JP' } })
    const shelfTitles = (recommend: ReturnType<typeof useRecommendStore>) =>
      recommend.homeFeedShelves.map(shelf => `${shelf.title}:${shelf.items.map(item => item.videoId).join(',')}`)

    it('shows the first page at once and keeps paging with the first page locale', async () => {
      const second = deferred<unknown>()
      router.on('get_home_feed',
        () => firstPage(carousel('Quick picks', song('a'), continuationItem('shelf-more')), continuationItem('page2')),
        () => second.promise,
        () => appended(song('a2')))
      const recommend = useRecommendStore()

      const pending = recommend.fetchHomeFeed(false)
      await flushPromises()
      expect(shelfTitles(recommend)).toEqual(['Quick picks:a'])
      expect(recommend.homeFeedLoading).toBe(false)
      expect(recommend.homeFeedLoadingMore).toBe(true)

      second.resolve(appended(carousel('Albums', song('b')), continuationItem('page2')))
      await pending

      expect(router.callsOf('get_home_feed').map(call => call.args)).toEqual([
        {}, { continuation: 'page2', locale: { hl: 'ja', gl: 'JP' } }, { continuation: 'shelf-more', locale: { hl: 'ja', gl: 'JP' } },
      ])
      expect(shelfTitles(recommend)).toEqual(['Quick picks:a,a2', 'Albums:b'])
      expect(recommend.homeFeedLoadingMore).toBe(false)
      expect(recommend.isLoading).toBe(false)
    })

    it('keeps the loaded shelves when a later page fails and resumes from that page', async () => {
      router.on('get_home_feed',
        () => firstPage(carousel('Quick picks', song('a')), continuationItem('page2')),
        () => { throw 'HTTP 503' },
        () => appended(carousel('Later', song('b'))))
      const recommend = useRecommendStore()

      await recommend.fetchHomeFeed(true)
      expect(shelfTitles(recommend)).toEqual(['Quick picks:a'])
      expect(recommend.homeFeedLoadMoreError).toBe('HTTP 503')
      expect(recommend.homeFeedError).toBeNull()

      await recommend.retryHomeFeedContinuation()
      expect(router.callsOf('get_home_feed').at(-1)?.args).toEqual({ continuation: 'page2', locale: { hl: 'ja', gl: 'JP' } })
      expect(shelfTitles(recommend)).toEqual(['Quick picks:a', 'Later:b'])
      expect(recommend.homeFeedLoadMoreError).toBeNull()
    })

    it('reports a failed first page separately from a failed continuation', async () => {
      router.on('get_home_feed', () => { throw 'offline' })
      const recommend = useRecommendStore()

      await recommend.fetchHomeFeed(false)

      expect(recommend.homeFeedError).toBe('offline')
      expect(recommend.homeFeedLoadMoreError).toBeNull()
      await recommend.retryHomeFeedContinuation()
      expect(router.callsOf('get_home_feed')).toHaveLength(1)
    })

    it('reuses the feed for the same sign-in state and reloads it when the state changes', async () => {
      router.on('get_home_feed', () => firstPage(carousel('Guest', song('g'))), () => firstPage(carousel('Signed in', song('s'))))
      const recommend = useRecommendStore()

      await recommend.ensureHomeFeed(false)
      await recommend.ensureHomeFeed(false)
      expect(router.callsOf('get_home_feed')).toHaveLength(1)

      await recommend.ensureHomeFeed(true)
      expect(router.callsOf('get_home_feed')).toHaveLength(2)
      expect(shelfTitles(recommend)).toEqual(['Signed in:s'])
    })

    it('joins the request that is already loading instead of starting another one', async () => {
      const first = deferred<unknown>()
      router.on('get_home_feed', () => first.promise)
      const recommend = useRecommendStore()

      const loading = recommend.ensureHomeFeed(false)
      const joined = recommend.ensureHomeFeed(false)
      first.resolve(firstPage(carousel('Guest', song('g'))))
      await Promise.all([loading, joined])

      expect(router.callsOf('get_home_feed')).toHaveLength(1)
    })

    it('stops when a continuation is offered again for the same request', async () => {
      router.on('get_home_feed',
        () => firstPage(carousel('Quick picks', song('a')), continuationItem('loop')),
        () => appended(carousel('More', song('b')), continuationItem('loop')))
      const recommend = useRecommendStore()

      await recommend.fetchHomeFeed(false)

      expect(router.callsOf('get_home_feed')).toHaveLength(2)
      expect(recommend.homeFeedLoadingMore).toBe(false)
    })

    it('does not report a failure that arrives after the account changed', async () => {
      const second = deferred<unknown>()
      router.on('get_home_feed', () => firstPage(carousel('Old', song('a')), continuationItem('page2')), () => second.promise)
      const recommend = useRecommendStore()

      const pending = recommend.fetchHomeFeed(true)
      await flushPromises()
      recommend.invalidatePlatform('youtube')
      second.reject('HTTP 503')
      await pending

      expect(recommend.homeFeedError).toBeNull()
      expect(recommend.homeFeedLoadMoreError).toBeNull()
      await recommend.retryHomeFeedContinuation()
      expect(router.callsOf('get_home_feed')).toHaveLength(2)
    })

    it('stops paging once the account changes mid-way', async () => {
      const second = deferred<unknown>()
      router.on('get_home_feed', () => firstPage(carousel('Old', song('a')), continuationItem('page2')), () => second.promise)
      const recommend = useRecommendStore()

      const pending = recommend.fetchHomeFeed(true)
      await flushPromises()
      expect(recommend.homeFeedLoadingMore).toBe(true)
      recommend.invalidatePlatform('youtube')
      expect(recommend.homeFeedLoadingMore).toBe(false)
      expect(recommend.isLoading).toBe(false)
      second.resolve(appended(carousel('Stale', song('x')), continuationItem('page3')))
      await pending

      expect(recommend.homeFeedShelves).toEqual([])
      expect(router.callsOf('get_home_feed')).toHaveLength(2)
    })
  })

  describe('YouTube content preferences', () => {
    const feedPage = (title: string) => ({ data: { contents: { sectionListRenderer: { contents: [{ musicCarouselShelfRenderer: {
      header: { musicCarouselShelfBasicHeaderRenderer: { title: { runs: [{ text: title }] } } },
      contents: [{ musicTwoRowItemRenderer: { title: { runs: [{ text: 'Song' }] }, navigationEndpoint: { watchEndpoint: { videoId: 's' } } } }],
    } }] } } }, locale: { hl: 'fr', gl: 'CA' } })

    // 对齐 Android catalogKeyFlow：换了语言、地区或过滤开关，已经用到的首页和资料库按新目录重拉
    it('reloads the feed and library that are in use and drops responses for the old catalog', async () => {
      const staleLibrary = deferred<unknown>()
      router.on('get_home_feed', () => feedPage('Old catalog'), () => feedPage('New catalog'))
      router.on('get_user_playlists', () => staleLibrary.promise, () => youtubeLibraryResponse([{ id: 'VLnew', subtitle: '3 songs' }]))
      const recommend = useRecommendStore()
      await recommend.fetchHomeFeed(true)
      const pendingLibrary = recommend.fetchUserPlaylists('youtube')
      const revision = recommend.youtubeCatalogRevision

      recommend.reloadYouTubeCatalog()
      expect(recommend.youtubeCatalogRevision).toBe(revision + 1)
      expect(recommend.homeFeedShelves).toEqual([])
      staleLibrary.resolve(youtubeLibraryResponse([{ id: 'VLold', subtitle: '2 songs' }]))
      await pendingLibrary
      await flushPromises()

      expect(router.callsOf('get_home_feed')).toHaveLength(2)
      expect(router.callsOf('get_user_playlists')).toHaveLength(2)
      expect(recommend.homeFeedShelves.map(shelf => shelf.title)).toEqual(['New catalog'])
      expect(recommend.userPlaylists.youtube?.map(playlist => playlist.id)).toEqual(['VLnew'])
      expect(mocks.toasts).toEqual([])
    })

    // 监听跟 store 同寿命：设置页早已卸载、保存失败后才由防抖重试保存成功，也要按新目录重拉
    it('reloads the catalog when new preferences are saved, without any settings page mounted', async () => {
      vi.stubGlobal('window', { __TAURI_INTERNALS__: {} })
      router.on('get_home_feed', () => feedPage('Old catalog'), () => feedPage('New catalog'))
      router.on('save_settings', args => args?.settings)
      const recommend = useRecommendStore()
      const settings = useSettingsStore()
      expect(await settings.persistNow()).toBe(true)
      await recommend.fetchHomeFeed(true)

      router.set('save_settings', () => { throw new Error('disk full') })
      settings.youtubeContentLanguage = 'ja'
      expect(await settings.persistNow()).toBe(false)
      await flushPromises()
      // 后端仍是旧偏好，重拉只会拿回旧目录
      expect(router.callsOf('get_home_feed')).toHaveLength(1)

      router.set('save_settings', args => args?.settings)
      settings.volume = 0.3
      expect(await settings.persistNow()).toBe(true)
      await flushPromises()
      expect(router.callsOf('get_home_feed')).toHaveLength(2)
      expect(recommend.homeFeedShelves.map(shelf => shelf.title)).toEqual(['New catalog'])

      // 与目录无关的保存不再重拉
      settings.volume = 0.4
      expect(await settings.persistNow()).toBe(true)
      await flushPromises()
      expect(router.callsOf('get_home_feed')).toHaveLength(2)
    })

    it('does not start requests for YouTube data that was never loaded', () => {
      const recommend = useRecommendStore()

      recommend.reloadYouTubeCatalog()

      expect(router.calls).toEqual([])
      expect(recommend.youtubeCatalogRevision).toBe(1)
    })
  })
})
