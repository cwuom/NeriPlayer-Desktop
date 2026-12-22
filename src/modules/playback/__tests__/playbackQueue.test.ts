import { describe, expect, it } from 'vitest'
import {
  isQueueReplacement,
  resolvePlaybackQueueStartIndex,
  resolveQueueEntryIndex,
  type PlaybackQueueTrackIdentity,
} from '@/modules/playback/playbackQueue'

const tracks: PlaybackQueueTrackIdentity[] = [
  { id: 'first', playlistKey: 'membership:first' },
  { id: 'second', playlistKey: 'membership:second-a' },
  { id: 'second', playlistKey: 'membership:second-b' },
  { id: 'third', playlistKey: 'membership:third' },
]

describe('isQueueReplacement', () => {
  const list = (ids: string) => [...ids].map(id => ({ id }))

  it.each([
    ['abc', 'xy', '别的歌单'],
    ['abc', 'abxy', '和原队列有几首重复的歌单'],
    ['abc', 'x', '只播一首别的歌'],
    ['abc', '', '清空'],
  ])('treats %s → %s as another list (%s)', (before, after) => {
    expect(isQueueReplacement(list(before), list(after))).toBe(true)
  })

  it.each([
    ['', 'abc', '空队列放进第一批歌'],
    ['abc', 'cab', '排序'],
    ['abc', 'abcxyz', '往后加歌'],
    ['abcd', 'a', '删歌'],
    ['abc', 'axc', '换掉一首'],
  ])('treats %s → %s as an edit (%s)', (before, after) => {
    expect(isQueueReplacement(list(before), list(after))).toBe(false)
  })
})

describe('resolvePlaybackQueueStartIndex', () => {
  it('returns -1 for an empty queue', () => {
    expect(resolvePlaybackQueueStartIndex([], 'second')).toBe(-1)
  })

  it('resolves by track id and falls back to the first track', () => {
    expect(resolvePlaybackQueueStartIndex(tracks)).toBe(0)
    expect(resolvePlaybackQueueStartIndex(tracks, 'third')).toBe(3)
    expect(resolvePlaybackQueueStartIndex(tracks, 'missing')).toBe(0)
    expect(resolvePlaybackQueueStartIndex(tracks, '  second  ')).toBe(1)
  })

  it('prefers the playlist membership key over the track id', () => {
    expect(resolvePlaybackQueueStartIndex(tracks, 'second', 'membership:second-b')).toBe(2)
    expect(resolvePlaybackQueueStartIndex(tracks, 'second', 'missing-membership')).toBe(1)
  })
})

describe('resolveQueueEntryIndex', () => {
  it('follows the same object after the queue shifts', () => {
    const entry = tracks[2]
    expect(resolveQueueEntryIndex([{ id: 'new' }, ...tracks], entry, 2)).toBe(3)
  })

  it('finds a replaced copy by identity, nearest to where the menu was opened', () => {
    const copies = [{ id: 'x' }, { ...tracks[1] }, { id: 'y' }, { id: 'z' }, { ...tracks[1] }]
    expect(resolveQueueEntryIndex(copies, tracks[1], 4)).toBe(4)
    expect(resolveQueueEntryIndex(copies, tracks[1], 0)).toBe(1)
  })

  it('returns -1 once the entry has left the queue', () => {
    expect(resolveQueueEntryIndex(tracks.filter(track => track !== tracks[3]), tracks[3], 3)).toBe(-1)
  })
})
