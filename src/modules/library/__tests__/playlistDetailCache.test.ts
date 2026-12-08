import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  getCachedPlaylistDetail,
  replacePlaylistDetailCache,
  shouldKeepCachedDetail,
  type CachedDetailPreview,
} from '@/modules/library/playlistDetailCache'
import type { TrackInfo } from '@/types/track'

function preview(shown: boolean): CachedDetailPreview {
  return { markFresh() {}, shown: async () => shown }
}

describe('shouldKeepCachedDetail', () => {
  it('完整结果总是替换缓存，不等待缓存读取', async () => {
    const pending: CachedDetailPreview = { markFresh() {}, shown: () => new Promise(() => {}) }
    await expect(shouldKeepCachedDetail(pending, false, () => 300, 100)).resolves.toBe(false)
  })

  it('分页中断时保留曲目更多的已展示缓存（#73）', async () => {
    await expect(shouldKeepCachedDetail(preview(true), true, () => 300, 100)).resolves.toBe(true)
  })

  it('分页中断但结果不比缓存少时使用新结果', async () => {
    await expect(shouldKeepCachedDetail(preview(true), true, () => 100, 100)).resolves.toBe(false)
    await expect(shouldKeepCachedDetail(preview(true), true, () => 80, 100)).resolves.toBe(false)
  })

  it('没有展示缓存时使用不完整的新结果', async () => {
    await expect(shouldKeepCachedDetail(preview(false), true, () => 0, 100)).resolves.toBe(false)
  })
})

describe('replacePlaylistDetailCache', () => {
  const track = (id: number): TrackInfo => ({
    id: `bilibili:BV${id}`, title: `video ${id}`, artist: 'uploader', album: '', durationMs: 0, coverUrl: '', audioUrl: '',
  })
  const ids = async (key: string) => (await getCachedPlaylistDetail(key))?.tracks.map(item => item.id) ?? null

  afterEach(() => { vi.useRealTimers() })

  it('收藏夹被清空时删掉旧缓存，不再显示已删除的曲目', async () => {
    await replacePlaylistDetailCache('bilibili-favorite:emptied', { tracks: [track(1), track(2)] })
    expect(await ids('bilibili-favorite:emptied')).toEqual(['bilibili:BV1', 'bilibili:BV2'])

    await replacePlaylistDetailCache('bilibili-favorite:emptied', { tracks: [] })

    expect(await ids('bilibili-favorite:emptied')).toBeNull()
  })

  it('原样重写会刷新写入时间，缓存不会按最初的写入时间过期', async () => {
    vi.useFakeTimers()
    const day = 24 * 60 * 60 * 1000
    await replacePlaylistDetailCache('bilibili-favorite:unchanged', { tracks: [track(1)] })
    vi.advanceTimersByTime(6 * day)
    await replacePlaylistDetailCache('bilibili-favorite:unchanged', { tracks: [track(1)] })
    vi.advanceTimersByTime(2 * day)

    expect(await ids('bilibili-favorite:unchanged')).toEqual(['bilibili:BV1'])
  })
})
