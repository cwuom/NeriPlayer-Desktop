import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve()))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

import { publishMediaMetadata } from '../mediaMetadata'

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

  it('fills missing optional fields and swallows a failed update', async () => {
    invoke.mockImplementationOnce(() => Promise.reject(new Error('no session')))
    publishMediaMetadata({ id: 'lan:1', title: 'Song', artist: 'A' } as TrackInfo)
    expect(invoke).toHaveBeenCalledWith('update_media_metadata', {
      id: 'lan:1', title: 'Song', artist: 'A', album: '', coverUrl: null, durationMs: 0,
    })
    await Promise.resolve()
  })
})
