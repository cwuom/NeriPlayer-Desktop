import { describe, expect, it } from 'vitest'
import { createPlaylistDropTracker } from '../usePlaylistFileDrop'

describe('createPlaylistDropTracker', () => {
  it('lights up only for playlist files and hands them over on drop', () => {
    const tracker = createPlaylistDropTracker(() => true)
    tracker.handle({ type: 'enter', paths: ['/music/cover.jpg', '/music/Road Trip.M3U8', '/music/old.m3u'] })
    expect(tracker.active).toBe(true)
    expect(tracker.handle({ type: 'over' })).toEqual([])
    expect(tracker.active).toBe(true)
    expect(tracker.handle({ type: 'drop', paths: ['/music/cover.jpg', '/music/Road Trip.M3U8', '/music/old.m3u'] }))
      .toEqual(['/music/Road Trip.M3U8', '/music/old.m3u'])
    expect(tracker.active).toBe(false)
  })

  it('ignores drags without playlists and cancelled drags', () => {
    const tracker = createPlaylistDropTracker(() => true)
    tracker.handle({ type: 'enter', paths: ['C:\\Music\\song.flac'] })
    expect(tracker.active).toBe(false)
    expect(tracker.handle({ type: 'drop', paths: ['C:\\Music\\song.flac'] })).toEqual([])
    tracker.handle({ type: 'enter', paths: ['C:\\Music\\list.m3u8'] })
    tracker.handle({ type: 'leave' })
    expect(tracker.active).toBe(false)
  })

  it('stays quiet while importing is not possible', () => {
    let enabled = false
    const tracker = createPlaylistDropTracker(() => enabled)
    tracker.handle({ type: 'enter', paths: ['/a.m3u'] })
    expect(tracker.active).toBe(false)
    expect(tracker.handle({ type: 'drop', paths: ['/a.m3u'] })).toEqual([])
    enabled = true
    expect(tracker.handle({ type: 'drop', paths: ['/a.m3u', '/a.m3u'] })).toEqual(['/a.m3u'])
  })
})
