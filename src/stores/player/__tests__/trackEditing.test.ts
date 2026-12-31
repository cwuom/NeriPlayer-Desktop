import { describe, expect, it } from 'vitest'
import { ref } from 'vue'
import { SongCorrections } from '@/modules/mods/app/corrections'
import { customInfoOnly } from '@/modules/lyrics/customInfo'
import { originalOf, relabeled } from '@/modules/mods/app/labels'
import { createTrackEditing } from '@/stores/player/trackEditing'
import type { TrackInfo } from '@/types/track'
import { getTrackCoverUrl } from '@/utils/trackCover'

function track(id: string, playlistKey?: string): TrackInfo {
  return { id, playlistKey, title: id, artist: 'artist', album: '', durationMs: 180_000, coverUrl: '', audioUrl: '' }
}

function editing(current: TrackInfo) {
  const currentTrack = ref<TrackInfo | null>(current)
  return { currentTrack, ...createTrackEditing(currentTrack, ref([]), ref(-1)) }
}

/** 照播放器的做法换歌：放的是队列里的那一份 */
function editingQueue(...songs: TrackInfo[]) {
  const queue = ref(songs)
  const currentTrack = ref<TrackInfo | null>(queue.value[0])
  const queueIndex = ref(0)
  const editor = createTrackEditing(currentTrack, queue, queueIndex)
  const playAt = (index: number) => {
    queueIndex.value = index
    currentTrack.value = queue.value[index]
  }
  return { queue, currentTrack, playAt, save: editor.saveCustomTrackInfo, ...editor }
}

/** 同步来的分 P：每一集的 id 都是整个视频的 */
function videoPart(cid: number): TrackInfo {
  return { ...track('bilibili:BV1xx411c7mD'), title: `P${cid}`, source: 'bilibili', album: `Bilibili|${cid}|BV1xx411c7mD` }
}

describe('relabelTracks', () => {
  it('changes the queue and the playing song, and touches nothing when nothing changed', () => {
    const queue = ref([track('a'), track('b')])
    const currentTrack = ref<TrackInfo | null>(track('a'))
    const { relabelTracks } = createTrackEditing(currentTrack, queue, ref(0))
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
    const player = editingQueue({ ...track('a'), coverUrl: 'own cover' })
    expect(player.hasOriginalTrackInfo()).toBe(false)
    player.save({ title: 'first', artist: 'me', coverUrl: 'c1' })
    player.save({ title: 'second' })
    expect(player.hasOriginalTrackInfo()).toBe(true)
    player.restoreOriginalTrackInfo()
    for (const song of [player.currentTrack.value, player.queue.value[0]]) {
      expect(song).toMatchObject({ title: 'a', artist: 'artist', coverUrl: 'own cover' })
    }
    // 明确写空，后端才会清掉歌单里存着的
    expect(player.currentTrack.value?.syncPayload).toMatchObject({ customName: null, customArtist: null, customCoverUrl: null })
    expect(player.hasOriginalTrackInfo()).toBe(false)
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value?.title).toBe('a')
  })

  it('restores blank fields, and songs renamed on the phone', () => {
    const player = editingQueue(
      { ...track('a'), artist: '' },
      { ...track('b'), title: 'renamed', coverUrl: 'mine', syncPayload: { name: 'own', custom_name: 'renamed', customCoverUrl: 'mine', coverUrl: 'own cover' } },
      { ...track('c'), title: 'renamed', syncPayload: { customName: 'renamed' } },
    )
    player.save({ title: 'x', artist: 'me' })
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value).toMatchObject({ title: 'a', artist: '' })
    player.playAt(1)
    player.save({ artist: '' })
    expect(player.currentTrack.value?.artist).toBe('artist')
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value).toMatchObject({ title: 'own', artist: 'artist', coverUrl: 'own cover' })
    expect(player.currentTrack.value?.syncPayload).not.toHaveProperty('custom_name')
    player.playAt(2)
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value?.title).toBe('renamed')
  })

  it('restores fields that were empty after several edits', () => {
    const player = editingQueue({ ...track('a'), artist: '' })
    player.save({ artist: 'me', coverUrl: 'c1' })
    player.save({ title: 'x', artist: 'me too', coverUrl: 'c2' })
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value).toMatchObject({ title: 'a', artist: '', coverUrl: '' })
    player.save({ artist: 'me' })
    player.save({ artist: '' })
    expect(player.currentTrack.value?.artist).toBe('')
  })

  it('restores a name that an older version left empty', () => {
    const player = editingQueue({ ...track('a'), title: '', syncPayload: { originalName: 'own' } })
    expect(player.hasOriginalTrackInfo()).toBe(true)
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value?.title).toBe('own')
  })

  it('does not bring a cleared cover back', () => {
    const player = editingQueue({ ...track('a'), coverUrl: 'own cover' })
    player.save({ coverUrl: '' })
    expect(getTrackCoverUrl(player.currentTrack.value)).toBe('')
  })

  it.each(['customCoverUrl', 'custom_cover_url'])('drops a cover the user had set as %s when it is cleared', (key) => {
    const player = editingQueue({ ...track('a'), coverUrl: 'mine', syncPayload: { [key]: 'mine', originalCoverUrl: 'own cover' } })
    player.save({ coverUrl: '' })
    for (const song of [player.currentTrack.value!, player.queue.value[0]]) {
      expect(getTrackCoverUrl(song)).toBe('own cover')
      // 歌单里存着的也要清掉，原来的留着
      expect(customInfoOnly(song, ['coverUrl']).syncPayload).toEqual({ customCoverUrl: null, originalCoverUrl: 'own cover' })
    }
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value?.coverUrl).toBe('own cover')
  })

  it.each([
    ['a name set here', { customName: 'mine', custom_artist: 'me', originalName: 'own', originalArtist: 'singer' }],
    ['a name set on the phone', { name: 'own', artist: 'singer', custom_name: 'mine', customArtist: 'me' }],
    // 同步以后显示的是歌曲自己的，不是记着的原来的
    ['a song that was renamed since', { name: 'own', artist: 'singer', customName: 'mine', customArtist: 'me', originalName: 'first', originalArtist: 'band' }],
  ])('shows the own name of the song once %s is cleared', (_, syncPayload) => {
    const player = editingQueue({ ...track('a'), title: 'mine', artist: 'me', syncPayload })
    player.save({ title: '', artist: ' ' })
    for (const song of [player.currentTrack.value!, player.queue.value[0]]) {
      expect(song).toMatchObject({ title: 'own', artist: 'singer' })
      // 留着的话，同步以后又会显示出来
      expect(customInfoOnly(song, ['title', 'artist']).syncPayload).toMatchObject({ customName: null, customArtist: null })
    }
    expect(player.hasOriginalTrackInfo()).toBe(false)
  })

  it('clears only what was edited, so names saved in a playlist stay', () => {
    const player = editingQueue(track('a'))
    player.save({ artist: 'me' })
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value?.syncPayload).toEqual({ customArtist: null, originalArtist: null, syncMetadataVersion: 1 })
  })

  it('keeps lyrics and the offset saved after the edit when the info is restored', () => {
    const player = editingQueue({ ...track('a'), syncPayload: { matchedLyric: 'old', userLyricOffsetMs: 50 } })
    player.save({ title: 'mine' })
    player.patchCurrentTrackSyncPayload({ ...player.currentTrack.value?.syncPayload, matchedLyric: 'new', userLyricOffsetMs: 200 })
    player.restoreOriginalTrackInfo()
    expect(player.queue.value[0]).toMatchObject({ title: 'a', syncPayload: { matchedLyric: 'new', userLyricOffsetMs: 200 } })
  })

  it('does not offer to restore a song whose lyrics alone were edited', () => {
    const player = editingQueue(track('a'))
    player.patchCurrentTrackSyncPayload({ matchedLyric: 'new' })
    expect(player.hasOriginalTrackInfo()).toBe(false)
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
    const player = editingQueue(track('a'), track('b'))
    player.save({ title: 'edited' })
    player.playAt(1)
    expect(player.hasOriginalTrackInfo()).toBe(false)
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value).toEqual(track('b'))
  })

  it('keeps the edited info after switching to another song and back', () => {
    const player = editingQueue(track('bilibili:1:2'), track('b'))
    const edited = { title: 'mine', artist: 'me', coverUrl: 'cover' }
    player.save(edited)
    player.playAt(1)
    player.playAt(0)
    expect(player.currentTrack.value).toMatchObject({ ...edited, syncPayload: { customName: 'mine' } })
    expect(player.queue.value[1]).toEqual(track('b'))
  })

  it('restores an earlier edited song in the queue too, after another one was edited', () => {
    const player = editingQueue(track('a'), track('b'))
    player.save({ title: 'edited a' })
    player.playAt(1)
    player.save({ title: 'edited b' })
    player.playAt(0)
    player.restoreOriginalTrackInfo()
    player.playAt(1)
    expect(player.currentTrack.value?.title).toBe('edited b')
    player.playAt(0)
    expect(player.currentTrack.value?.title).toBe('a')
  })

  it('can restore when the song was picked outside the queue and comes back from it', () => {
    const player = editingQueue({ ...track('a', 'favorites:a'), syncPayload: { matchedLyric: 'own' } })
    player.currentTrack.value = { ...track('a'), title: 'name of the download' }
    player.save({ title: 'mine' })
    player.playAt(0)
    expect(player.currentTrack.value).toMatchObject({
      title: 'mine', playlistKey: 'favorites:a', syncPayload: { matchedLyric: 'own', originalName: 'a' },
    })
    player.restoreOriginalTrackInfo()
    expect(player.currentTrack.value?.title).toBe('a')
  })

  it('does not write onto another part of the same video', () => {
    const unknown = { ...videoPart(33), album: '' }
    const player = editingQueue(videoPart(11), videoPart(22), unknown)
    player.save({ title: 'mine' })
    expect(player.queue.value.map(({ title }) => title)).toEqual(['mine', 'P22', 'P33'])
    expect(player.queue.value.slice(1)).toEqual([videoPart(22), unknown])
    // 队列里只有还没查出是哪一集的那一份时，就是它
    player.queue.value = [unknown]
    player.save({ title: 'again' })
    expect(player.queue.value[0].title).toBe('again')
  })

  it('touches no part when it cannot tell which one is playing', () => {
    const player = editingQueue(videoPart(11), videoPart(22))
    const before = player.queue.value
    player.currentTrack.value = { ...videoPart(33), album: '' }
    player.save({ title: 'mine' })
    expect(player.queue.value).toBe(before)
  })

  it('changes only the playing entry when the part is unknown and others share the id', () => {
    const unknown = { ...videoPart(33), album: '' }
    const player = editingQueue(videoPart(11), videoPart(22), unknown, { ...unknown })
    player.playAt(0)
    player.currentTrack.value = { ...unknown }
    player.save({ title: 'from outside' })
    expect(player.queue.value.map(({ title }) => title)).toEqual(['P11', 'P22', 'P33', 'P33'])
    player.playAt(2)
    player.save({ title: 'mine' })
    player.save({ artist: 'me' })
    expect(player.queue.value.map(({ title }) => title)).toEqual(['P11', 'P22', 'mine', 'P33'])
    expect(player.queue.value[2].artist).toBe('me')
  })

  it('restores a name an older version left empty although a mod shows one instead', async () => {
    const player = editingQueue({ ...track('a'), title: '', syncPayload: { originalName: 'cleared name' } })
    const corrections = new SongCorrections(async song => ({ ...song, title: 'by a mod' }), player.relabelTracks)
    await corrections.correct(player.currentTrack.value!, () => true)
    expect(player.currentTrack.value?.title).toBe('by a mod')
    expect(player.hasOriginalTrackInfo()).toBe(true)
    expect(player.restoreOriginalTrackInfo()).toEqual(['title'])
    expect(player.currentTrack.value?.title).toBe('cleared name')
  })

  it('keeps what each copy of a song remembers when lyrics are saved or one field is restored', () => {
    const player = editingQueue({ ...track('a', 'favorites:a'), title: 'renamed', syncPayload: { customName: 'renamed', originalName: 'in the playlist' } })
    player.currentTrack.value = { ...track('a'), title: 'name of the download' }
    player.save({ artist: 'me' })
    player.patchCurrentTrackSyncPayload({ ...player.currentTrack.value?.syncPayload, matchedLyric: 'new' })
    expect(player.queue.value[0].syncPayload).toMatchObject({
      matchedLyric: 'new', customName: 'renamed', originalName: 'in the playlist', customArtist: 'me',
    })
    player.restoreOriginalTrackInfo()
    expect(player.queue.value[0]).toMatchObject({ title: 'renamed', artist: 'artist', syncPayload: { customName: 'renamed', matchedLyric: 'new' } })
  })

  it('leaves the queue alone when the playing song is not in it', () => {
    const queue = ref([track('b'), track('')])
    const before = queue.value
    const currentTrack = ref<TrackInfo | null>(track('a'))
    const { updateCurrentTrackInfo } = createTrackEditing(currentTrack, queue, ref(0))
    updateCurrentTrackInfo({ title: 'mine' })
    currentTrack.value = track('')
    updateCurrentTrackInfo({ title: 'mine' })
    expect(queue.value).toBe(before)
  })

  it('still knows the own name when only another field is edited under a mod', () => {
    const player = editingQueue(relabeled(track('modded'), { title: 'by a mod' }))
    player.save({ artist: 'me' })
    for (const song of [player.currentTrack.value!, player.queue.value[0]]) {
      expect(song).toMatchObject({ title: 'by a mod', artist: 'me' })
      expect(originalOf(song)).toMatchObject({ title: 'modded', artist: 'me' })
    }
  })

  it('remembers the own name in the queue when the user writes the very name a mod shows', () => {
    const player = editingQueue(relabeled(track('same'), { title: 'by a mod' }))
    player.currentTrack.value = { ...player.queue.value[0] }
    player.save({ title: 'by a mod' })
    expect(player.queue.value[0].syncPayload).toMatchObject({ customName: 'by a mod', originalName: 'same' })
  })

  it('does not bring an undone edit back with the mod, which also changed another field', async () => {
    const player = editingQueue(track('two fields'))
    const corrections = new SongCorrections(async song => ({ ...song, title: 'two fields', artist: 'by a mod' }), player.relabelTracks)
    player.save({ title: 'mine' })
    await corrections.correct(player.currentTrack.value!, () => true)
    player.restoreOriginalTrackInfo()
    corrections.restore()
    expect(player.currentTrack.value).toMatchObject({ title: 'two fields', artist: 'artist' })
    expect(player.queue.value[0]).toMatchObject({ title: 'two fields', artist: 'artist' })
  })

  // 模组换上的名字也可能正好就是原来的
  it.each(['by a mod', 'corrected'])('restores the own name after a mod showed "%s" again', async (shown) => {
    const player = editingQueue(track('corrected'))
    const corrections = new SongCorrections(async song => ({ ...song, title: shown }), player.relabelTracks)
    await corrections.correct(player.currentTrack.value!, () => true)
    player.save({ title: 'mine' })
    await corrections.correct(player.currentTrack.value!, () => true)
    expect(player.currentTrack.value?.title).toBe(shown)
    player.restoreOriginalTrackInfo()
    corrections.restore()
    expect(originalOf(player.queue.value[0]).title).toBe('corrected')
    expect(player.currentTrack.value?.title).toBe('corrected')
  })
})
