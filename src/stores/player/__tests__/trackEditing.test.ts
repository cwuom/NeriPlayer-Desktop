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

/** 照播放器的做法换歌：放的是队列里的那一份 */
function editingQueue(...songs: TrackInfo[]) {
  const queue = ref(songs)
  const currentTrack = ref<TrackInfo | null>(queue.value[0])
  const playAt = (index: number) => { currentTrack.value = queue.value[index] }
  return { queue, currentTrack, playAt, ...createTrackEditing(currentTrack, queue) }
}

/** 同步来的分 P：每一集的 id 都是整个视频的 */
function videoPart(cid: number): TrackInfo {
  return { ...track('bilibili:BV1xx411c7mD'), title: `P${cid}`, source: 'bilibili', album: `Bilibili|${cid}|BV1xx411c7mD` }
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

  it('keeps the edited info after switching to another song and back', () => {
    const player = editingQueue(track('bilibili:1:2'), track('b'))
    const edited = { title: 'mine', artist: 'me', coverUrl: 'cover' }
    player.updateCurrentTrackInfo(edited)
    player.patchCurrentTrackSyncPayload({ customName: 'mine' })
    player.playAt(1)
    player.playAt(0)
    expect(player.currentTrack.value).toMatchObject({ ...edited, syncPayload: { customName: 'mine' } })
    expect(player.queue.value[1]).toEqual(track('b'))
  })

  it('restores an earlier edited song in the queue too, after another one was edited', () => {
    const player = editingQueue(track('a'), track('b'))
    player.updateCurrentTrackInfo({ title: 'edited a' })
    player.patchCurrentTrackSyncPayload({ customName: 'edited a' })
    player.playAt(1)
    player.updateCurrentTrackInfo({ title: 'edited b' })
    player.playAt(0)
    player.restoreOriginalTrackInfo()
    expect(player.hasOriginalTrackInfo()).toBe(false)
    player.playAt(1)
    expect(player.currentTrack.value?.title).toBe('edited b')
    player.playAt(0)
    expect(player.currentTrack.value).toMatchObject({ title: 'a', syncPayload: undefined })
  })

  it('does not write onto another part of the same video', () => {
    const player = editingQueue(videoPart(11), videoPart(22))
    player.updateCurrentTrackInfo({ title: 'mine' })
    player.patchCurrentTrackSyncPayload({ customName: 'mine', subAudioId: '11' })
    expect(player.queue.value[1]).toEqual(videoPart(22))
    player.playAt(1)
    expect(player.hasOriginalTrackInfo()).toBe(false)
  })

  it('leaves the queue alone when the playing song is not in it', () => {
    const queue = ref([track('b'), track('')])
    const before = queue.value
    const currentTrack = ref<TrackInfo | null>(track('a'))
    const { updateCurrentTrackInfo } = createTrackEditing(currentTrack, queue)
    updateCurrentTrackInfo({ title: 'mine' })
    currentTrack.value = track('')
    updateCurrentTrackInfo({ title: 'mine' })
    expect(queue.value).toBe(before)
  })

  it('goes back to the name a mod shows without taking it for the own name', () => {
    const player = editingQueue(relabeled(track('modded'), { title: 'by a mod' }))
    player.updateCurrentTrackInfo({ title: 'mine' })
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value?.title).toBe('by a mod')
    expect(originalOf(player.queue.value[0]).title).toBe('modded')
  })
})
