import { beforeEach, describe, expect, it, vi } from 'vitest'
import {
  clearYouTubeTrackAlbumCache,
  lookupYouTubeTrackAlbum,
  youtubeVideoIdOf,
  type YouTubeTrackAlbum,
} from '@/modules/youtube/youtubeTrackAlbum'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

const ALBUM: YouTubeTrackAlbum = { browseId: 'MPREb_album', title: ' Album ' }

describe('youtubeTrackAlbum', () => {
  beforeEach(() => clearYouTubeTrackAlbumCache())

  it('only YouTube Music track ids carry a video id', () => {
    expect(youtubeVideoIdOf('youtube:abc')).toBe('abc')
    expect(youtubeVideoIdOf('youtube: ')).toBeNull()
    expect(youtubeVideoIdOf('netease:1')).toBeNull()
    expect(youtubeVideoIdOf(undefined)).toBeNull()
  })

  it('looks each track up once and shares in-flight requests', async () => {
    const fetcher = vi.fn(async () => ALBUM)
    const [first, second] = await Promise.all([
      lookupYouTubeTrackAlbum('v1', fetcher),
      lookupYouTubeTrackAlbum('v1', fetcher),
    ])
    expect(first).toEqual({ browseId: 'MPREb_album', title: 'Album' })
    expect(second).toBe(first)
    await lookupYouTubeTrackAlbum('v1', fetcher)
    expect(fetcher).toHaveBeenCalledTimes(1)
  })

  it('tracks without an album resolve to null and are remembered', async () => {
    const fetcher = vi.fn(async () => null)
    expect(await lookupYouTubeTrackAlbum('mv', fetcher)).toBeNull()
    expect(await lookupYouTubeTrackAlbum('mv', fetcher)).toBeNull()
    expect(fetcher).toHaveBeenCalledTimes(1)
    expect(await lookupYouTubeTrackAlbum('blank', async () => ({ browseId: '', title: 'x' }))).toBeNull()
  })

  it('failed lookups are retried next time', async () => {
    const fetcher = vi.fn()
      .mockRejectedValueOnce(new Error('offline'))
      .mockResolvedValueOnce(ALBUM)
    await expect(lookupYouTubeTrackAlbum('v2', fetcher)).rejects.toThrow('offline')
    expect(await lookupYouTubeTrackAlbum('v2', fetcher)).toMatchObject({ browseId: 'MPREb_album' })
    expect(fetcher).toHaveBeenCalledTimes(2)
  })

  it('keeps only the most recently used tracks', async () => {
    const fetcher = vi.fn(async (id: string) => ({ browseId: `MPREb_${id}`, title: id }))
    await lookupYouTubeTrackAlbum('keep', fetcher)
    for (let index = 0; index < 199; index += 1) await lookupYouTubeTrackAlbum(`t${index}`, fetcher)
    // 再用一次 keep，它就成了最近使用的，后面挤出去的是 t0
    await lookupYouTubeTrackAlbum('keep', fetcher)
    await lookupYouTubeTrackAlbum('overflow', fetcher)
    const calls = fetcher.mock.calls.length
    await lookupYouTubeTrackAlbum('keep', fetcher)
    expect(fetcher.mock.calls.length).toBe(calls)
    await lookupYouTubeTrackAlbum('t0', fetcher)
    expect(fetcher.mock.calls.length).toBe(calls + 1)
  })
})
