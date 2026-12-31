import { ref } from 'vue'
import { describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { createQueueNavigation, type QueueNavigationContext } from '../queueNavigation'

vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ show() {}, error() {} }) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))

const track = (id: string, title = id) => ({ id, title }) as TrackInfo

function setup(ids: string, playing: number, { shuffle = false, removed = false, removedLast = false } = {}) {
  const tracks = [...ids].map(id => track(id))
  const context = {
    queue: ref(tracks), queueIndex: ref(playing), currentTrack: ref(tracks[playing] ?? null),
    nextQueueOffset: ref(removed ? 0 : 1), queueSelectionNeedsPlayback: ref(removed || removedLast), shuffleEnabled: ref(shuffle),
    shuffleBag: ref([0, 4]), shuffleHistory: ref([1]), shuffleFuture: ref([3]),
    savePlayerState: vi.fn(),
  }
  const { addTracksToQueueNext } = createQueueNavigation(context as unknown as QueueNavigationContext)
  const add = (chosen: string, limit?: number) => addTracksToQueueNext([...chosen].map(id => track(id)), limit)
  const order = () => context.queue.value.map(item => item.id).join('')
  return { ...context, add, addTracks: addTracksToQueueNext, order }
}

describe('playing a selection next', () => {
  it('puts the songs right after the playing one in their own order', () => {
    const player = setup('abc', 1)
    expect(player.add('xyz')).toEqual({ added: 3, full: 0 })
    expect(player.order()).toBe('abxyzc')
    expect(player.queueIndex.value).toBe(1)
    expect(player.savePlayerState).toHaveBeenCalledOnce()
  })

  it('moves songs that are queued already and leaves the playing one where it is', () => {
    const player = setup('abcde', 2)
    expect(player.add('ecxa')).toEqual({ added: 3, full: 0 })
    expect(player.order()).toBe('bcexad')
    expect(player.queue.value[player.queueIndex.value].id).toBe('c')
  })

  it('moves only the first copy of a song that is queued twice', () => {
    const player = setup('axbx', 0)
    player.add('x')
    expect(player.order()).toBe('axbx')
    player.add('bx')
    expect(player.order()).toBe('abxx')
  })

  it('leaves the playing copy alone when the same song is queued before it as well', () => {
    const player = setup('bab', 2)
    expect(player.add('b')).toEqual({ added: 0, full: 0 })
    expect(player.order()).toBe('bab')
  })

  it('changes nothing when only the playing song was chosen', () => {
    const player = setup('abc', 1)
    expect(player.add('b')).toEqual({ added: 0, full: 0 })
    expect(player.order()).toBe('abc')
    expect(player.savePlayerState).not.toHaveBeenCalled()
  })

  it('leaves out new songs a full queue has no room for, queued ones still move', () => {
    const player = setup('abc', 0)
    expect(player.add('xcyz', 5)).toEqual({ added: 3, full: 1 })
    expect(player.order()).toBe('axcyb')
  })

  it('comes before the waiting song when the playing one was just removed', () => {
    const player = setup('abc', 1, { removed: true })
    expect(player.add('xb')).toEqual({ added: 2, full: 0 })
    expect(player.order()).toBe('axbc')
    expect(player.queueIndex.value).toBe(1)
    expect(player.currentTrack.value?.id).toBe('x')
  })

  it('goes to the beginning when no song is selected', () => {
    const player = setup('abc', -1)
    expect(player.add('xc')).toEqual({ added: 2, full: 0 })
    expect(player.order()).toBe('xcab')
    expect(player.queueIndex.value).toBe(-1)
  })

  it('is played in order with shuffle on, and every other place still means the same song', () => {
    const player = setup('abcde', 2, { shuffle: true })
    const songsAt = (places: number[]) => places.map(place => player.queue.value[place].id).join('')
    player.add('xay')
    expect(player.order()).toBe('bcxayde')
    expect(songsAt(player.shuffleFuture.value)).toBe('dyax')
    expect(songsAt(player.shuffleBag.value)).toBe('e')
    expect(songsAt(player.shuffleHistory.value)).toBe('b')
  })

  it('also moves the waiting song with shuffle on, it has not been played yet', () => {
    const player = setup('abcde', 2, { shuffle: true, removed: true })
    expect(player.add('cx')).toEqual({ added: 2, full: 0 })
    expect(player.order()).toBe('abcxde')
    expect(player.queue.value[player.queueIndex.value]).toBe(player.currentTrack.value)
    expect(player.currentTrack.value?.id).toBe('c')
    expect(player.shuffleFuture.value.map(place => player.queue.value[place].id).join('')).toBe('dxc')
  })

  it('starts with the chosen songs when the last song was removed and the one before it is chosen again', () => {
    const player = setup('ab', 1, { removedLast: true })
    expect(player.add('bx')).toEqual({ added: 2, full: 0 })
    expect(player.order()).toBe('abx')
    expect(player.queueIndex.value + player.nextQueueOffset.value).toBe(1)
  })

  describe('parts of one Bilibili video', () => {
    const part = (cid?: number) => ({
      ...track('bilibili:7', `part ${cid}`), source: 'bilibili', album: cid ? `Bilibili|${cid}|BV1` : 'Bilibili',
    }) as TrackInfo
    const titles = (player: ReturnType<typeof setup>) => player.queue.value.map(item => item.title)

    it('are different songs', () => {
      const player = setup('ab', 0)
      player.queue.value = [part(1), track('a'), part(2)]
      expect(player.addTracks([part(3), part(2)])).toEqual({ added: 2, full: 0 })
      expect(titles(player)).toEqual(['part 1', 'part 3', 'part 2', 'a'])
    })

    it('share an entry that does not say which part it is only once', () => {
      const player = setup('ab', 0)
      player.queue.value = [track('a'), part(), part(2)]
      expect(player.addTracks([part(1), part(2)], 3)).toEqual({ added: 2, full: 0 })
      expect(titles(player)).toEqual(['a', 'part 1', 'part 2'])

      player.queue.value = [track('a'), part()]
      expect(player.addTracks([part(1), part(2)], 2)).toEqual({ added: 1, full: 1 })
      expect(titles(player)).toEqual(['a', 'part 1'])

      // 选中的里也有没写的，不能把另一 P 能用的位置占了
      player.queue.value = [part(1), part()]
      expect(player.addTracks([part(), part(2)], 2)).toEqual({ added: 1, full: 0 })
      expect(titles(player)).toEqual(['part 1', 'part 2'])

      // 正在播的没写是哪一 P，也只能当成其中一首
      player.queue.value = [part(), track('a')]
      expect(player.addTracks([part(1), part(2)])).toEqual({ added: 1, full: 0 })
      expect(titles(player)).toEqual(['part undefined', 'part 2', 'a'])
    })

    it('stay the same song when one side does not say which part it is', () => {
      const player = setup('ab', 0)
      player.queue.value = [part(), track('a')]
      expect(player.addTracks([part(1)])).toEqual({ added: 0, full: 0 })
      expect(titles(player)).toEqual(['part undefined', 'a'])
    })
  })
})
