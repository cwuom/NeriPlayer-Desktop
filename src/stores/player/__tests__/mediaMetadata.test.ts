import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ref, watch } from 'vue'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve()))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

import { announceResolvedPart, publishMediaMetadata } from '../mediaMetadata'

describe('system media metadata mirror', () => {
  beforeEach(() => invoke.mockClear())

  it('sends the track details the media session shows', () => {
    publishMediaMetadata({
      id: 'netease:1', title: 'Song', artist: 'A', album: 'Album', coverUrl: 'https://c/1.jpg', durationMs: 1000,
    } as TrackInfo)
    expect(invoke).toHaveBeenCalledWith('update_media_metadata', {
      id: 'netease:1', title: 'Song', artist: 'A', album: 'Album', coverUrl: 'https://c/1.jpg', durationMs: 1000,
    })
  })

  it('carries the playback request a new track belongs to', () => {
    publishMediaMetadata({ id: 'netease:2', title: 'Next', artist: 'A' } as TrackInfo, undefined, 42)
    expect(invoke).toHaveBeenCalledWith('update_media_metadata', expect.objectContaining({ id: 'netease:2', requestGeneration: 42 }))
  })

  it('names the part of a video once it is known', () => {
    const track = { id: 'bilibili:170001', title: 'P1', artist: 'A', album: 'Bilibili|11|BV1' } as TrackInfo
    publishMediaMetadata(track)
    expect(invoke).toHaveBeenCalledWith('update_media_metadata', expect.objectContaining({ id: 'bilibili:170001:11' }))

    invoke.mockClear()
    const current = ref<TrackInfo | null>(track)
    const noticed = vi.fn()
    watch(() => current.value?.album, noticed, { flush: 'sync' })
    announceResolvedPart(current, 'bilibili:170001:11', 7)
    expect(invoke).not.toHaveBeenCalled()

    // 取流时就地改原对象，不经过响应式代理
    track.album = 'Bilibili|22|BV1'
    expect(noticed).not.toHaveBeenCalled()
    announceResolvedPart(current, 'bilibili:170001:11', 7)
    expect(noticed).toHaveBeenCalledTimes(1)
    expect(invoke).toHaveBeenCalledWith('update_media_metadata', expect.objectContaining({ id: 'bilibili:170001:22', requestGeneration: 7 }))
  })

  it('fills missing optional fields and swallows a failed update', async () => {
    invoke.mockImplementationOnce(() => Promise.reject(new Error('no session')))
    publishMediaMetadata({ id: 'lan:1', title: 'Song', artist: 'A' } as TrackInfo)
    expect(invoke).toHaveBeenCalledWith('update_media_metadata', {
      id: 'lan:1', title: 'Song', artist: 'A', album: '', coverUrl: null, durationMs: 0,
    })
    await Promise.resolve()
  })
})
