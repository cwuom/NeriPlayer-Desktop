import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import type { TrackInfo } from '@/types/track'
import { flushPromises } from '@/stores/__tests__/storeTestUtils'
import { installMemoryStorage } from '@/utils/__tests__/memoryStorage'
import { usePlaylistSort } from '../usePlaylistSort'

const mocks = vi.hoisted(() => ({ trackPlays: vi.fn() }))
vi.mock('@/stores/playbackStats', () => ({ usePlaybackStatsStore: () => ({ trackPlays: mocks.trackPlays }) }))

const STORAGE_KEY = 'neri:playlist-sort'
const song = (title: string, extra: Partial<TrackInfo> = {}): TrackInfo => ({
  id: title, title, artist: '', album: '', durationMs: 0, coverUrl: '', audioUrl: '', ...extra,
})
const titles = (tracks: TrackInfo[]) => tracks.map(track => track.title)

const plays = (playCount: number) => ({ playCount, totalListenMs: playCount * 1000, lastPlayedAt: playCount })

beforeEach(() => {
  mocks.trackPlays.mockReset()
  installMemoryStorage()
})
afterEach(() => vi.unstubAllGlobals())

describe('playlist sort', () => {
  it('keeps the playlist itself untouched and returns it as is in the default order', () => {
    const source = ref([song('b'), song('a')])
    const sort = usePlaylistSort('local:1')
    const shown = sort.apply(source)
    expect(shown.value).toBe(source.value)

    sort.sortBy('title')
    expect(titles(shown.value)).toEqual(['a', 'b'])
    expect(titles(source.value)).toEqual(['b', 'a'])
    expect(sort.active).toBe(true)
  })

  it('remembers each playlist separately and forgets the ones back in the default order', () => {
    const first = usePlaylistSort('local:1')
    first.sortBy('artist')
    first.setDescending(true)
    usePlaylistSort('local:2').sortBy('title')

    const again = usePlaylistSort('local:1')
    expect([again.by, again.descending]).toEqual(['artist', true])
    expect(usePlaylistSort('local:2').by).toBe('title')
    expect(usePlaylistSort('local:3').active).toBe(false)

    again.sortBy('default')
    again.setDescending(false)
    expect(Object.keys(JSON.parse(localStorage.getItem(STORAGE_KEY)!))).toEqual(['local:2'])
  })

  it('offers the added time only when some song has one, without losing the saved choice', () => {
    usePlaylistSort('netease:1').sortBy('title')
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ 'netease:1': { by: 'added', descending: true } }))
    const times = ref<Record<string, number>>({})
    const sort = usePlaylistSort('netease:1')
    const shown = sort.apply(ref([song('old'), song('new')]), track => times.value[track.id])
    expect(sort.options).not.toContain('added')
    expect(sort.by).toBe('default')
    // 记住的是倒着排，退回默认顺序时不能把整张歌单倒过来
    expect([sort.descending, sort.active]).toEqual([false, false])
    expect(titles(shown.value)).toEqual(['old', 'new'])

    times.value = { old: 1, new: 2 }
    expect(sort.options).toContain('added')
    expect(sort.descending).toBe(true)
    expect(titles(shown.value)).toEqual(['new', 'old'])
  })

  it('sorts by the album people see, not the platform prefix stored with it', () => {
    const sort = usePlaylistSort('local:1')
    const shown = sort.apply(ref([
      song('video', { album: 'Bilibili|123' }), song('z', { album: 'NeteaseAbbey Road' }), song('y', { album: 'Blue' }),
    ]))
    sort.sortBy('album')
    expect(titles(shown.value)).toEqual(['z', 'y', 'video'])
  })

  it('follows the page to another playlist but not while the page is leaving', () => {
    usePlaylistSort('bilibili:2').sortBy('title')
    const key = ref<string | null>('bilibili:1')
    const sort = usePlaylistSort(() => key.value)
    sort.sortBy('artist')
    key.value = null
    expect(sort.by).toBe('artist')
    key.value = 'bilibili:2'
    expect(sort.by).toBe('title')
  })

  it('works without readable storage and keeps only the latest 300 playlists', () => {
    localStorage.setItem(STORAGE_KEY, 'not json')
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    expect(usePlaylistSort('local:1').by).toBe('default')

    const many = Object.fromEntries(Array.from({ length: 300 }, (_, index) => [`local:${index}`, { by: 'title', descending: false }]))
    localStorage.setItem(STORAGE_KEY, JSON.stringify(many))
    usePlaylistSort('local:new').sortBy('title')
    const kept = Object.keys(JSON.parse(localStorage.getItem(STORAGE_KEY)!))
    expect(kept).toHaveLength(300)
    expect(kept).toContain('local:new')
    expect(kept).not.toContain('local:0')
  })

  it('starts with the newest and the most, and keeps the direction when picked again', () => {
    mocks.trackPlays.mockResolvedValue([])
    const sort = usePlaylistSort('local:1')
    sort.apply(ref([song('a', { addedAt: 1 })]))
    for (const [by, descending] of [['added', true], ['title', false], ['plays', true], ['duration', false]] as const) {
      sort.sortBy(by)
      expect([sort.by, sort.descending]).toEqual([by, descending])
    }
    sort.setDescending(true)
    sort.sortBy('duration')
    expect(sort.descending).toBe(true)
  })

  it('reads the plays only when needed, and only for new songs as the playlist loads', async () => {
    mocks.trackPlays.mockImplementation(async (tracks: TrackInfo[]) => tracks.map(({ title }) => (title === 'never' ? null : plays(title.length))))
    const source = ref([song('xx'), song('never'), song('xxxx')])
    const sort = usePlaylistSort('local:1')
    const shown = sort.apply(source)
    expect(mocks.trackPlays).not.toHaveBeenCalled()

    sort.sortBy('plays')
    await flushPromises()
    expect(titles(shown.value)).toEqual(['xxxx', 'xx', 'never'])
    expect(sort.playsOf(source.value[1]!)).toBeNull()

    const more = song('xxx')
    expect(sort.playsOf(more)).toBeUndefined()
    source.value = [...source.value, more]
    await flushPromises()
    expect(titles(mocks.trackPlays.mock.lastCall![0])).toEqual(['xxx'])
    expect(titles(shown.value)).toEqual(['xxxx', 'xxx', 'xx', 'never'])

    sort.sortBy('played')
    await flushPromises()
    expect(mocks.trackPlays.mock.lastCall![0]).toHaveLength(4)
    expect(mocks.trackPlays).toHaveBeenCalledTimes(3)
  })

  it('keeps the playlist order when the plays cannot be read, and ignores answers that come too late', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    const source = ref([song('b'), song('a')])
    const sort = usePlaylistSort('local:1')
    const shown = sort.apply(source)
    mocks.trackPlays.mockRejectedValueOnce(new Error('busy'))
    sort.sortBy('plays')
    await flushPromises()
    expect(titles(shown.value)).toEqual(['b', 'a'])
    expect(sort.playsOf(source.value[0]!)).toBeUndefined()

    let answerLate = (_: unknown) => {}
    mocks.trackPlays.mockReturnValueOnce(new Promise((resolve) => { answerLate = resolve }))
    sort.sortBy('listened')
    await flushPromises()
    mocks.trackPlays.mockResolvedValueOnce([plays(1), plays(2)])
    sort.sortBy('played')
    await flushPromises()
    answerLate([plays(9), plays(1)])
    await flushPromises()
    expect(titles(shown.value)).toEqual(['a', 'b'])
  })
})
