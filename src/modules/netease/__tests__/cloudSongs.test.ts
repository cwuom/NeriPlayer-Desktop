import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import {
  canQueueNeteaseCloudTracks,
  fetchNeteaseCloudPage,
  isNeteaseCloudLoginRequired,
  loadNeteaseCloudPages,
  neteaseCloudCoverUrl,
  neteaseCloudSongToTrack,
  nextNeteaseCloudOffset,
  type NeteaseCloudPage,
  type NeteaseCloudSnapshot,
} from '../cloudSongs'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

function page(ids: number[], patch: Partial<NeteaseCloudPage> = {}): NeteaseCloudPage {
  return {
    songs: ids.map(id => ({
      id, name: `song-${id}`, artist: 'artist', album: '', albumId: 0, durationMs: 1000, coverUrl: null,
    })),
    consumed: ids.length,
    totalCount: 0,
    usedBytes: 10,
    maxBytes: 100,
    hasMore: false,
    fingerprint: `page-${ids.join(',')}`,
    ...patch,
  }
}

async function loadAll(pages: NeteaseCloudPage[]) {
  const offsets: number[] = []
  const snapshots: NeteaseCloudSnapshot[] = []
  const result = await loadNeteaseCloudPages(async (offset) => {
    offsets.push(offset)
    const next = pages.shift()
    if (!next) throw new Error('unexpected page request')
    return next
  }, snapshot => snapshots.push(snapshot), () => true)
  return { offsets, snapshots, result }
}

function ids(snapshot: NeteaseCloudSnapshot | null | undefined) {
  return snapshot?.tracks.map(track => track.id)
}

describe('netease cloud songs', () => {
  beforeEach(() => invoke.mockReset())

  it('requests one page per offset through the backend command', async () => {
    invoke.mockResolvedValue(page([1]))
    await expect(fetchNeteaseCloudPage(200)).resolves.toMatchObject({ consumed: 1 })
    expect(invoke).toHaveBeenCalledWith('get_netease_cloud_page', { offset: 200 })
  })

  it('maps cloud songs to playable NetEase tracks with list-sized covers', () => {
    expect(neteaseCloudSongToTrack({
      id: 11, name: 'Cloud Song', artist: 'Singer', album: 'Cloud Album', albumId: 99, durationMs: 1234,
      coverUrl: 'https://p1.music.126.net/a.jpg',
    })).toEqual({
      id: 'netease:11', title: 'Cloud Song', artist: 'Singer', album: 'Cloud Album', durationMs: 1234,
      coverUrl: 'https://p1.music.126.net/a.jpg?param=300y300', audioUrl: '',
    })
    expect(neteaseCloudSongToTrack(page([2]).songs[0]).coverUrl).toBe('')
  })

  it('recognises the login-required error string from the backend', () => {
    expect(isNeteaseCloudLoginRequired('API error: NETEASE_CLOUD_LOGIN_REQUIRED')).toBe(true)
    expect(isNeteaseCloudLoginRequired(new Error('NETEASE_API code=500'))).toBe(false)
    expect(isNeteaseCloudLoginRequired(undefined)).toBe(false)
  })

  it('only lets a fully loaded list be queued as a whole', () => {
    expect(canQueueNeteaseCloudTracks(true, false)).toBe(true)
    expect(canQueueNeteaseCloudTracks(true, true)).toBe(false)
    expect(canQueueNeteaseCloudTracks(false, false)).toBe(false)
    expect(canQueueNeteaseCloudTracks(false, true)).toBe(false)
  })

  it('uses the newest track that has artwork as the cloud cover', () => {
    const track = (id: string, coverUrl: string): TrackInfo => ({
      id, title: id, artist: '', album: '', durationMs: 0, coverUrl, audioUrl: '',
    })
    expect(neteaseCloudCoverUrl([track('1', '  '), track('2', 'newest.jpg'), track('3', 'older.jpg')])).toBe('newest.jpg')
    expect(neteaseCloudCoverUrl([track('1', '')])).toBe('')
    expect(neteaseCloudCoverUrl([])).toBe('')
  })

  it('advances by consumed items and stops on the last page, an empty page or the count limit', () => {
    expect(nextNeteaseCloudOffset(page([1, 2], { hasMore: true }), 200)).toBe(202)
    expect(nextNeteaseCloudOffset(page([1, 2]), 0)).toBeNull()
    expect(nextNeteaseCloudOffset(page([], { hasMore: true }), 0)).toBeNull()
    expect(nextNeteaseCloudOffset(page([1, 2], { hasMore: true, totalCount: 2 }), 0)).toBeNull()
    expect(nextNeteaseCloudOffset(page([1, 2], { hasMore: true, totalCount: 5 }), 0)).toBe(2)
  })

  it('shows every page as it arrives and marks the list complete only when the server says so', async () => {
    const { offsets, snapshots, result } = await loadAll([
      page([1, 2], { hasMore: true, totalCount: 5, consumed: 3 }),
      page([2, 4], { usedBytes: 20, maxBytes: 200 }),
    ])

    expect(offsets).toEqual([0, 3])
    expect(snapshots.map(ids)).toEqual([['netease:1', 'netease:2'], ['netease:1', 'netease:2', 'netease:4']])
    expect(snapshots[0]).toMatchObject({ incomplete: true, loadingMore: true, totalCount: 5 })
    expect(result).toMatchObject({ incomplete: false, loadingMore: false, totalCount: 3, usedBytes: 20, maxBytes: 200 })
  })

  it('stops on a repeated raw page and keeps the list marked incomplete', async () => {
    const first = page([1, 2], { hasMore: true, fingerprint: 'same' })
    const { offsets, snapshots, result } = await loadAll([first, { ...first, songs: [] }])

    expect(offsets).toEqual([0, 2])
    expect(snapshots).toHaveLength(1)
    expect(result).toMatchObject({ incomplete: true, loadingMore: false })
    expect(ids(result)).toEqual(['netease:1', 'netease:2'])
  })

  it('keeps an empty or count-limited page with hasMore as an incomplete prefix', async () => {
    const empty = await loadAll([page([1], { hasMore: true }), page([], { hasMore: true })])
    expect(empty.offsets).toEqual([0, 1])
    expect(empty.result).toMatchObject({ incomplete: true })

    const counted = await loadAll([page([1, 2], { hasMore: true, totalCount: 2 })])
    expect(counted.offsets).toEqual([0])
    expect(counted.result).toMatchObject({ incomplete: true, totalCount: 2 })
  })

  it('drops pages that arrive after the load was superseded', async () => {
    const onPage = vi.fn()
    const result = await loadNeteaseCloudPages(async () => page([1]), onPage, () => false)
    expect(result).toBeNull()
    expect(onPage).not.toHaveBeenCalled()
  })
})
