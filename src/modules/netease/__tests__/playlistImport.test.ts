import { describe, expect, it } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { neteaseAddedTimes, wholePlaylistWithTimes } from '../playlistImport'

const track = (id: number) => ({ id: `netease:${id}`, title: String(id) }) as TrackInfo

describe('importing a NetEase playlist', () => {
  it('reads when each song was added and skips unusable times', () => {
    const playlist = { trackIds: [{ id: 1, at: 900 }, { id: 2, at: 0 }, { id: 3 }, { id: 4, at: 'soon' }, null, { id: 5, at: 100 }] }
    expect(neteaseAddedTimes(playlist)).toEqual({ 'netease:1': 900, 'netease:5': 100 })
    expect(neteaseAddedTimes(undefined)).toEqual({})
  })

  it('keeps the times only when the whole playlist is chosen', () => {
    const all = [track(1), track(2)]
    const times = { 'netease:1': 900 }
    expect(wholePlaylistWithTimes(all, all, times)?.map(item => [item.id, item.addedAt]))
      .toEqual([['netease:1', 900], ['netease:2', 0]])
    expect(wholePlaylistWithTimes([...all].reverse(), all, times)?.map(item => item.id)).toEqual(['netease:1', 'netease:2'])
    expect(wholePlaylistWithTimes([all[0]], all, times)).toBeNull()
    expect(wholePlaylistWithTimes([], [], times)).toBeNull()
  })

  it('leaves the songs on the page untouched and gives up without any time', () => {
    const all = [track(1)]
    wholePlaylistWithTimes(all, all, { 'netease:1': 900 })
    expect(all[0]).not.toHaveProperty('addedAt')
    expect(wholePlaylistWithTimes(all, all, {})).toBeNull()
  })
})
