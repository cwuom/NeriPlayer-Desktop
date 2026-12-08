import { readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'
import type { TrackInfo } from '@/types/track'
import {
  isYouTubePlaylistCacheFresh,
  loadYouTubePlaylist,
  YOUTUBE_PLAYLIST_CACHE_FRESHNESS_MS,
  youtubePlaylistCacheKey,
  youtubePlaylistCacheValue,
  youtubePlaylistSignature,
  type YouTubePlaylistCacheValue,
  type YouTubePlaylistRemoteDetail,
} from '@/modules/youtube/youtubePlaylistLoad'

const NOW = 1_800_000_000_000
const PLAYLIST_ID = 'PLdemo'

function tracks(...ids: string[]): TrackInfo[] {
  return ids.map(id => ({ id: `youtube:${id}`, title: id, artist: '', album: '', durationMs: 0, coverUrl: '', audioUrl: '', source: 'youtube' }))
}

function remote(ids: string[], incomplete: boolean, playlistName = 'Remote'): YouTubePlaylistRemoteDetail {
  return { playlistName, subtitle: '', coverUrl: '', tracks: tracks(...ids), contentLabels: {}, incomplete }
}

function cache(ids: string[], savedAt: number): YouTubePlaylistCacheValue {
  return youtubePlaylistCacheValue({ playlistName: 'Cached', subtitle: '', coverUrl: '', tracks: tracks(...ids), contentLabels: {} }, PLAYLIST_ID, savedAt)
}

type Reply = YouTubePlaylistRemoteDetail | Error

function harness(cached: YouTubePlaylistCacheValue | null, replies: { preview?: Reply; full?: Reply }) {
  const shown: string[] = []
  const requests: string[] = []
  const reply = (value: Reply | undefined) => value instanceof Error ? Promise.reject(value) : Promise.resolve(value ?? remote([], false))
  const loader = {
    readCache: async () => cached,
    fetchDetail: (maxPages?: number) => {
      requests.push(maxPages === 1 ? 'preview' : 'full')
      return reply(maxPages === 1 ? replies.preview : replies.full)
    },
    showCache: (value: YouTubePlaylistCacheValue) => { shown.push(`cache:${value.tracks.length}`) },
    showRemote: (detail: YouTubePlaylistRemoteDetail, loading: boolean) => {
      shown.push(`${detail.playlistName}:${detail.tracks.length}${loading ? ':loading' : ''}`)
    },
  }
  return { loader, shown, requests }
}

const STALE = NOW - YOUTUBE_PLAYLIST_CACHE_FRESHNESS_MS - 1
const firstPage = Array.from({ length: 100 }, (_, index) => `t${index}`)
const wholePlaylist = [...firstPage, 't100', 't101']

describe('YouTube playlist cache freshness', () => {
  it('treats caches younger than six hours as fresh', () => {
    expect(isYouTubePlaylistCacheFresh(cache(['a'], NOW - 1000), NOW)).toBe(true)
    expect(isYouTubePlaylistCacheFresh(cache(['a'], STALE), NOW)).toBe(false)
    expect(isYouTubePlaylistCacheFresh(cache([], NOW), NOW)).toBe(false)
    expect(isYouTubePlaylistCacheFresh({ ...cache(['a'], NOW), savedAt: undefined }, NOW)).toBe(false)
    // 墙钟回拨时不当作新鲜
    expect(isYouTubePlaylistCacheFresh(cache(['a'], NOW + 1000), NOW)).toBe(false)
  })

  it('signs the playlist id with the first hundred tracks', () => {
    expect(youtubePlaylistSignature(PLAYLIST_ID, tracks('a', 'b'))).toBe('PLdemo#youtube:a|youtube:b|')
    expect(youtubePlaylistSignature(PLAYLIST_ID, tracks(...wholePlaylist)))
      .toBe(youtubePlaylistSignature(PLAYLIST_ID, tracks(...firstPage)))
  })
})

describe('loadYouTubePlaylist', () => {
  it('shows a fresh cache without any request', async () => {
    const { loader, shown, requests } = harness(cache(['a'], NOW - 1000), {})
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'fresh-cache' })
    expect(shown).toEqual(['cache:1'])
    expect(requests).toEqual([])
  })

  it('keeps a stale cache when the first page signature still matches', async () => {
    const { loader, shown, requests } = harness(cache(wholePlaylist, STALE), { preview: remote(firstPage, true) })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'cache-confirmed' })
    expect(shown).toEqual(['cache:102'])
    expect(requests).toEqual(['preview'])
  })

  it('settles on the first page when it already holds the whole playlist', async () => {
    const { loader, shown, requests } = harness(cache(['old'], STALE), { preview: remote(['a', 'b'], false) })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'preview-complete' })
    expect(shown).toEqual(['cache:1', 'Remote:2'])
    expect(requests).toEqual(['preview'])
  })

  it('shows the changed first page before loading every page', async () => {
    const changed = ['new', ...firstPage.slice(1)]
    const { loader, shown, requests } = harness(cache(wholePlaylist, STALE), {
      preview: remote(changed, true, 'Preview'),
      full: remote([...changed, 't100'], false, 'Full'),
    })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'full' })
    expect(shown).toEqual(['cache:102', 'Preview:100:loading', 'Full:101'])
    expect(requests).toEqual(['preview', 'full'])
  })

  it('falls back to the cache when the full load fails', async () => {
    const failure = new Error('network')
    const { loader, shown } = harness(cache(wholePlaylist, STALE), {
      preview: remote(['changed'], true, 'Preview'),
      full: failure,
    })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'cache-fallback', error: failure })
    expect(shown).toEqual(['cache:102', 'Preview:1:loading', 'cache:102'])
  })

  it('keeps the stale cache when even the first page fails', async () => {
    const failure = new Error('offline')
    const { loader, shown, requests } = harness(cache(['a'], STALE), { preview: failure })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'cache-fallback', error: failure })
    expect(shown).toEqual(['cache:1'])
    expect(requests).toEqual(['preview'])
  })

  it('does not let an interrupted full load shorten a longer cache', async () => {
    const { loader, shown } = harness(cache(wholePlaylist, STALE), {
      preview: remote(['changed'], true, 'Preview'),
      full: remote(['changed', 'two'], true, 'Full'),
    })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'cache-fallback' })
    expect(shown.at(-1)).toBe('cache:102')
  })

  it('shows the first page early when nothing is cached', async () => {
    const { loader, shown, requests } = harness(null, {
      preview: remote(['a'], true, 'Preview'),
      full: remote(['a', 'b'], false, 'Full'),
    })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'full' })
    expect(shown).toEqual(['Preview:1:loading', 'Full:2'])
    expect(requests).toEqual(['preview', 'full'])
  })

  it('keeps the first page when the full load fails without a cache', async () => {
    const failure = new Error('network')
    const { loader, shown } = harness(null, { preview: remote(['a'], true, 'Preview'), full: failure })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'preview-only', error: failure })
    expect(shown).toEqual(['Preview:1:loading'])
  })

  it('retries with the full load when the first page fails and reports total failure', async () => {
    const failure = new Error('network')
    const { loader, requests } = harness(null, { preview: new Error('first'), full: failure })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'failed', error: failure })
    expect(requests).toEqual(['preview', 'full'])
  })

  it('uses the current time when no clock is given', async () => {
    const { loader, requests } = harness(cache(['a'], Date.now()), {})
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID })).toEqual({ outcome: 'fresh-cache' })
    expect(requests).toEqual([])
  })

  it('loads from the network as if nothing were cached when the cache cannot be read', async () => {
    const { loader, shown, requests } = harness(null, { preview: remote(['a'], false) })
    loader.readCache = () => Promise.reject(new Error('corrupt cache'))
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'preview-complete' })
    expect(shown).toEqual(['Remote:1'])
    expect(requests).toEqual(['preview'])
  })

  it('keeps a stale cache when the first page comes back empty', async () => {
    const { loader, shown, requests } = harness(cache(['a'], STALE), { preview: remote([], true) })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'cache-confirmed' })
    expect(shown).toEqual(['cache:1'])
    expect(requests).toEqual(['preview'])
  })

  it('shows a confirmed empty playlist instead of the stale cache', async () => {
    const emptied = { ...remote([], false, 'Emptied'), confirmedEmpty: true }
    const { loader, shown, requests } = harness(cache(['a', 'b'], STALE), { preview: emptied })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'preview-complete' })
    expect(shown).toEqual(['cache:2', 'Emptied:0'])
    expect(requests).toEqual(['preview'])
  })

  it('replaces the cache when the full load confirms the playlist was emptied', async () => {
    const { loader, shown } = harness(cache(wholePlaylist, STALE), {
      preview: remote(['changed'], true, 'Preview'),
      full: { ...remote([], false, 'Full'), confirmedEmpty: true },
    })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'full' })
    expect(shown.at(-1)).toBe('Full:0')
  })

  it('settles on a confirmed empty first page when nothing is cached', async () => {
    const emptied = { ...remote([], false, 'Emptied'), confirmedEmpty: true }
    const { loader, shown, requests } = harness(null, { preview: emptied, full: new Error('offline') })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'preview-complete' })
    expect(shown).toEqual(['Emptied:0'])
    expect(requests).toEqual(['preview'])
  })

  it('keeps a stale cache when a complete first page is empty without confirmation', async () => {
    const { loader, shown, requests } = harness(cache(['a'], STALE), { preview: remote([], false) })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'cache-confirmed' })
    expect(shown).toEqual(['cache:1'])
    expect(requests).toEqual(['preview'])
  })

  it('keeps the cache when the full load comes back empty', async () => {
    const { loader, shown } = harness(cache(wholePlaylist, STALE), {
      preview: remote(['changed'], true, 'Preview'),
      full: remote([], false, 'Full'),
    })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'cache-fallback' })
    expect(shown).toEqual(['cache:102', 'Preview:1:loading', 'cache:102'])
  })

  it('replaces a longer cache once every page has been loaded', async () => {
    const { loader, shown } = harness(cache(wholePlaylist, STALE), {
      preview: remote(['changed'], true, 'Preview'),
      full: remote(['changed', 'two'], false, 'Full'),
    })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'full' })
    expect(shown.at(-1)).toBe('Full:2')
  })

  it('waits for the full load when the first page is empty and nothing is cached', async () => {
    const { loader, shown, requests } = harness(null, { preview: remote([], true), full: remote(['a', 'b'], false, 'Full') })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'full' })
    expect(shown).toEqual(['Full:2'])
    expect(requests).toEqual(['preview', 'full'])
  })

  it('keeps the first page when the full load comes back empty without a cache', async () => {
    const { loader, shown } = harness(null, { preview: remote(['a'], true, 'Preview'), full: remote([], false, 'Full') })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, now: NOW })).toEqual({ outcome: 'preview-only' })
    expect(shown).toEqual(['Preview:1:loading'])
  })

  it('ignores the cache on a forced refresh', async () => {
    const { loader, shown, requests } = harness(cache(['a'], NOW - 1000), { preview: remote(['b'], false) })
    expect(await loadYouTubePlaylist(loader, { playlistId: PLAYLIST_ID, forceRefresh: true, now: NOW })).toEqual({ outcome: 'preview-complete' })
    expect(shown).toEqual(['Remote:1'])
    expect(requests).toEqual(['preview'])
  })
})

describe('youtubePlaylistCacheKey', () => {
  const alice = { loggedIn: true, nickname: 'Alice', avatarUrl: 'https://yt3.example/alice' }
  const bob = { loggedIn: true, nickname: 'Bob', avatarUrl: 'https://yt3.example/bob' }
  const guest = { loggedIn: false, nickname: null, avatarUrl: null }

  // 喜欢的音乐等歌单因账号而异：换号后 6 小时新鲜度捷径不能拿到上一个账号的曲目
  it('keeps account-relative playlists such as Liked Music apart per YouTube account', () => {
    const aliceKey = youtubePlaylistCacheKey('VLLM', 'ja/JP', alice)
    expect(aliceKey).not.toBeNull()
    expect(youtubePlaylistCacheKey('VLLM', 'ja/JP', bob)).not.toBe(aliceKey)
    expect(youtubePlaylistCacheKey('VLLM', 'ja/JP', guest)).not.toBe(aliceKey)
    expect(youtubePlaylistCacheKey('VLLM', 'ja/JP', { ...alice })).toBe(aliceKey)
    expect(youtubePlaylistCacheKey('VLLM', 'en/US', alice)).not.toBe(aliceKey)
    expect(aliceKey).not.toContain('Alice')
  })

  it('skips the cache until the saved content preferences are known', () => {
    expect(youtubePlaylistCacheKey('VLLM', null, alice)).toBeNull()
    expect(youtubePlaylistCacheKey('VLLM', null, guest)).toBeNull()
  })

  it('skips the cache while the signed-in account cannot be identified yet', () => {
    expect(youtubePlaylistCacheKey('VLLM', 'ja/JP', { ...alice, avatarUrl: null })).toBeNull()
    expect(youtubePlaylistCacheKey('VLLM', 'ja/JP', { ...alice, nickname: null })).toBeNull()
  })

  // 防抖保存完成前打开歌单：后端仍按旧偏好返回，键不能取前端还没存下的新语言地区
  it('is what the playlist page reads and writes with the saved preferences and current account', () => {
    const view = readFileSync(new URL('../../../views/YouTubePlaylistView.vue', import.meta.url), 'utf8')
    expect(view).toMatch(/youtubePlaylistCacheKey\(browseId, savedYouTubeCatalogKey\(settings\.savedSnapshot\), auth\.youtube\)/)
    expect(view).toMatch(/const cacheKey = playlistCacheKey\(browseId\)/)
    // 请求期间存下了新偏好，结果不再写进原来的键
    expect(view).toMatch(/const writable = !!cacheKey && cacheKey === playlistCacheKey\(browseId\)/)
    expect(view).not.toMatch(/youtubeCatalogKey\(settings[,)]/)
    expect(view).not.toMatch(/playlistDetailCacheKey\(/)
  })
})
