import { describe, expect, it } from 'vitest'
import { ref } from 'vue'
import { originalOf, relabeled } from '@/modules/mods/app/labels'
import { createTrackEditing } from '@/stores/player/trackEditing'
import type { TrackInfo } from '@/types/track'

function track(id: string, playlistKey?: string): TrackInfo {
  return { id, playlistKey, title: id, artist: 'artist', album: '', durationMs: 180_000, coverUrl: '', audioUrl: '' }
}

function editing(current: TrackInfo) {
  const currentTrack = ref<TrackInfo | null>(current)
  return { currentTrack, ...createTrackEditing(currentTrack, ref([])) }
}

describe('relabelTracks', () => {
  it('changes the queue and the playing song, and touches nothing when nothing changed', () => {
    const queue = ref([track('a'), track('b')])
    const currentTrack = ref<TrackInfo | null>(track('a'))
    const { relabelTracks } = createTrackEditing(currentTrack, queue)
    const [before, playing] = [queue.value, currentTrack.value]
    relabelTracks(same => same)
    expect([queue.value, currentTrack.value]).toEqual([before, playing])
    expect(queue.value).toBe(before)
    relabelTracks(one => (one.id === 'a' ? { ...one, title: 'A' } : one))
    expect([queue.value.map(({ title }) => title), currentTrack.value?.title]).toEqual([['A', 'b'], 'A'])
    currentTrack.value = null
    relabelTracks(one => ({ ...one, title: 'x' }))
    expect(queue.value.map(({ title }) => title)).toEqual(['x', 'x'])
  })
})

describe('createTrackEditing', () => {
  it('restores the info from before the first edit of the same track', () => {
    const { currentTrack, updateCurrentTrackInfo, restoreOriginalTrackInfo, hasOriginalTrackInfo } = editing(track('a'))
    updateCurrentTrackInfo({ title: 'first' })
    updateCurrentTrackInfo({ title: 'second' })
    expect(hasOriginalTrackInfo()).toBe(true)
    restoreOriginalTrackInfo()
    expect(currentTrack.value?.title).toBe('a')
    expect(hasOriginalTrackInfo()).toBe(false)
  })

  it('lets the user write the very name a mod showed', () => {
    const shown = relabeled(track('labels'), { title: 'by a mod' })
    const { currentTrack, updateCurrentTrackInfo } = editing(shown)
    // 没有动名字的改动不算
    updateCurrentTrackInfo({ syncPayload: {} })
    expect(originalOf(currentTrack.value!).title).toBe('labels')
    currentTrack.value = track('labels')
    updateCurrentTrackInfo({ title: 'by a mod' })
    expect(originalOf(currentTrack.value!).title).toBe('by a mod')
  })

  it('does not offer or apply the original of a track that is no longer playing', () => {
    const { currentTrack, updateCurrentTrackInfo, restoreOriginalTrackInfo, hasOriginalTrackInfo } = editing(track('a'))
    updateCurrentTrackInfo({ title: 'edited' })
    currentTrack.value = track('b')
    expect(hasOriginalTrackInfo()).toBe(false)
    restoreOriginalTrackInfo()
    expect(currentTrack.value?.id).toBe('b')
  })

  it('keeps an original of its own for the next edited track', () => {
    const { currentTrack, updateCurrentTrackInfo, restoreOriginalTrackInfo } = editing(track('a', 'q:1'))
    updateCurrentTrackInfo({ title: 'edited a' })
    // 同一首歌排在队列的另一个位置也算换歌
    currentTrack.value = { ...track('a', 'q:2'), title: 'a at 2' }
    updateCurrentTrackInfo({ title: 'edited again' })
    restoreOriginalTrackInfo()
    expect(currentTrack.value).toMatchObject({ playlistKey: 'q:2', title: 'a at 2' })
  })
})
