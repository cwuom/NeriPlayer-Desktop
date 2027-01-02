import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import { NO_SKIPS } from '@/modules/playback/playbackQueue'
import { createPauseGuard } from '@/stores/player/pauseGuard'
import { createQueueEditing, createShuffleOrder, type QueueEditingContext } from '@/stores/player/queueEditing'
import { createSleepTimer } from '@/stores/player/sleepTimer'
import type { TrackInfo } from '@/types/track'

const inSharedRoom = vi.hoisted(() => vi.fn(() => false))
vi.mock('@/stores/heartbeat/playbackDislikes', () => ({ inSharedRoom }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: vi.fn(() => ({ reportQueueReorder() {} })) }))

function track(id: string): TrackInfo {
  return { id, title: id, artist: 'artist', album: '', durationMs: 180_000, coverUrl: '', audioUrl: '' }
}

describe('createPauseGuard', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    vi.setSystemTime(10_000)
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  function guard(renderedMs = 42_000) {
    const setRenderedPosition = vi.fn((position: number) => position)
    return { ...createPauseGuard(() => renderedMs, setRenderedPosition), setRenderedPosition }
  }

  it('passes positions through until playback is paused', () => {
    const { normalizePositionAfterPause } = guard()
    expect(normalizePositionAfterPause(12_345)).toBe(12_345)
  })

  it('holds the frozen position and drops stale earlier reports right after pausing', () => {
    const { freezeRenderedPosition, normalizePositionAfterPause, setRenderedPosition } = guard()
    expect(freezeRenderedPosition()).toBe(42_000)
    expect(setRenderedPosition).toHaveBeenCalledWith(42_000)
    expect(normalizePositionAfterPause(41_000)).toBeNull()
    expect(normalizePositionAfterPause(41_900)).toBe(42_000)
    expect(normalizePositionAfterPause(43_000)).toBe(42_000)
  })

  it('accepts backend positions again after the guard window or an explicit clear', () => {
    const { freezeRenderedPosition, normalizePositionAfterPause, clearPauseGuard } = guard()
    freezeRenderedPosition()
    vi.setSystemTime(12_500)
    expect(normalizePositionAfterPause(30_000)).toBe(30_000)
    freezeRenderedPosition()
    clearPauseGuard()
    expect(normalizePositionAfterPause(30_000)).toBe(30_000)
  })
})

describe('createShuffleOrder', () => {
  function order(current = 1) {
    const state = {
      queue: ref(['a', 'b', 'c', 'd'].map(track)),
      queueIndex: ref(current),
      shuffleBag: ref<number[]>([]),
      shuffleHistory: ref<number[]>([]),
      shuffleFuture: ref<number[]>([]),
    }
    return { ...state, ...createShuffleOrder(state) }
  }

  it('rebuilds the unplayed bag from every slot except the current one', () => {
    const state = order(1)
    state.rebuildShuffleBag()
    expect([...state.shuffleBag.value].sort()).toEqual([0, 2, 3])
  })

  it('queues a play-next insertion on the future stack and shifts later slots', () => {
    const state = order()
    state.shuffleBag.value = [2, 3]
    state.shuffleHistory.value = [0]
    state.shuffleFuture.value = [3]
    state.shiftShuffleIndicesForPlayNext(2)
    expect(state.shuffleBag.value).toEqual([3, 4])
    expect(state.shuffleHistory.value).toEqual([0])
    expect(state.shuffleFuture.value).toEqual([4, 2])
  })

  it('drops a removed slot from every stack and closes the gap', () => {
    const state = order()
    state.shuffleBag.value = [0, 2, 3]
    state.shuffleHistory.value = [2]
    state.shuffleFuture.value = [3, 2]
    state.shiftShuffleIndicesForRemove(2)
    expect(state.shuffleBag.value).toEqual([0, 2])
    expect(state.shuffleHistory.value).toEqual([])
    expect(state.shuffleFuture.value).toEqual([2])
  })
})

describe('createQueueEditing', () => {
  function editing(room: { blocked?: boolean; blocksLocal?: boolean } = {}) {
    const queueEpoch = ref(0)
    const context = {
      queue: ref(['a', 'b', 'c'].map(track)), queueEpoch, queueIndex: ref(0), currentTrack: ref(track('a')),
      queueSelectionNeedsPlayback: ref(false), nextQueueOffset: ref(1), repeatMode: ref('off'), shuffleEnabled: ref(false),
      shuffleBag: ref([]), shuffleHistory: ref([]), shuffleFuture: ref([]),
      play: async () => {}, pause: async () => {}, savePlayerState() {}, maybePrefetchNext() {},
      blockedByListenTogether: () => room.blocked ?? false, blocksLocalSongInRoom: () => room.blocksLocal ?? false,
      rebuildShuffleBag() {}, shiftShuffleIndicesForRemove() {}, toggleShuffle: async () => {},
      queueSkips: () => NO_SKIPS, recordPassed() {},
    } as unknown as QueueEditingContext
    return { ...createQueueEditing(context), queue: context.queue, queueEpoch, context }
  }

  it('takes the order of a mod only while the queue is still the one it was asked about', () => {
    const { rearrangeQueue, queue, queueEpoch, context } = editing()
    const [a, b, c] = queue.value
    context.queueIndex.value = 0
    context.shuffleHistory.value = [2]
    expect(rearrangeQueue([a, b, c], [c, a, track('d')])).toBe(true)
    expect([queue.value.map(({ id }) => id), context.queueIndex.value, context.shuffleHistory.value]).toEqual([['c', 'a', 'd'], 1, []])
    // 还是用户放的那一个列表
    expect(queueEpoch.value).toBe(0)
    expect(rearrangeQueue([a, b, c], [a])).toBe(false)
    // 没有正在放的那首
    expect(rearrangeQueue(queue.value, [b, c])).toBe(false)
    context.currentTrack.value = null
    expect(rearrangeQueue(queue.value, [a])).toBe(false)
    context.currentTrack.value = a
    context.queueSelectionNeedsPlayback.value = true
    expect(rearrangeQueue(queue.value, [a])).toBe(false)
    expect(queue.value).toHaveLength(3)
  })

  it('keeps what the user edited while a mod was arranging the queue', () => {
    const { rearrangeQueue, queue } = editing()
    const asked = [...queue.value]
    queue.value = queue.value.map(item => (item.id === 'a' ? { ...item, title: 'mine' } : item))
    expect(rearrangeQueue(asked, [asked[2], asked[0], track('d')])).toBe(true)
    expect(queue.value.map(({ id, title }) => [id, title])).toEqual([['c', 'c'], ['a', 'mine'], ['d', 'd']])
  })

  it('draws the shuffle order again for an arranged queue', () => {
    const { rearrangeQueue, queue, context } = editing()
    context.shuffleEnabled.value = true
    const rebuild = vi.spyOn(context, 'rebuildShuffleBag')
    expect(createQueueEditing(context).rearrangeQueue(queue.value, [...queue.value].reverse())).toBe(true)
    expect(rebuild).toHaveBeenCalledOnce()
    expect(rearrangeQueue([...queue.value], queue.value)).toBe(true)
  })

  it('does not play a waiting song twice when it was started directly', () => {
    const { createTrackCommit, queue, context } = editing()
    context.shuffleEnabled.value = true
    context.queueIndex.value = 1
    context.currentTrack.value = queue.value[1]
    // 正在播的那首被移除后插进来的一批歌：选中的就是待播的第一首
    context.queueSelectionNeedsPlayback.value = true
    context.shuffleFuture.value = [2, 1]
    createTrackCommit(queue.value[1], 1, false, 1)()
    expect(context.shuffleFuture.value).toEqual([2])

    // 一批待播里没点第一首，点了后面的
    context.currentTrack.value = queue.value[0]
    context.queueIndex.value = 0
    context.shuffleFuture.value = [2, 1, 0]
    createTrackCommit(queue.value[2], 2, false, 1)()
    expect(context.shuffleFuture.value).toEqual([1, 0])
    context.shuffleFuture.value = [2]

    // 随机切歌自己已经取走了要播的那首，不会再动这里
    createTrackCommit(queue.value[2], 2, true, 1)()
    expect(context.shuffleFuture.value).toEqual([2])
  })

  it('gives the queue a new number only when a whole list takes over', () => {
    const { playAll, shufflePlay, clearQueue, addToQueueEnd, moveQueueItem, removeFromQueue, queue, queueEpoch } = editing()
    addToQueueEnd(track('d'))
    moveQueueItem(0, 2)
    removeFromQueue(1)
    expect(queueEpoch.value).toBe(0)

    // 重新播放同一个列表也算换过
    playAll([...queue.value])
    expect(queueEpoch.value).toBe(1)
    shufflePlay([track('x'), track('y')])
    expect(queueEpoch.value).toBe(2)
    playAll([])
    expect(queueEpoch.value).toBe(2)
    clearQueue()
    expect(queueEpoch.value).toBe(3)
  })

  it('brings a cleared queue back with its place and shuffle order', () => {
    const { clearQueue, addToQueueEnd, queue, queueEpoch, context } = editing()
    Object.assign(context.shuffleEnabled, { value: true })
    context.shuffleHistory.value = [2]
    context.shuffleBag.value = [1]
    const undo = clearQueue()
    // 清空后又加了一首，恢复时留在后面
    addToQueueEnd(track('d'))
    undo()
    expect(queue.value.map(item => item.id)).toEqual(['a', 'b', 'c', 'd'])
    expect([context.queueIndex.value, context.shuffleHistory.value, context.shuffleBag.value]).toEqual([0, [2], [1, 3]])
    expect(queueEpoch.value).toBe(2)
  })

  it('leaves a list started after clearing alone', () => {
    const { clearQueue, playAll, queue } = editing()
    const undo = clearQueue()
    playAll([track('x')])
    undo()
    expect(queue.value.map(item => item.id)).toEqual(['x'])
  })

  it('does not hand the cleared queue to a room that was joined since', () => {
    const { clearQueue, queue } = editing()
    const undo = clearQueue()
    inSharedRoom.mockReturnValue(true)
    expect(undo()).toBe(false)
    expect(queue.value).toEqual([])
    inSharedRoom.mockReturnValue(false)
    expect(undo()).toBe(true)
  })

  it('keeps another part of the same video that was added after clearing', () => {
    const { clearQueue, addToQueueEnd, queue, context } = editing()
    const part = (cid: string) => ({ ...track('bili:av1'), playlistKey: cid })
    queue.value = [track('a'), part('1')]
    context.queueIndex.value = 0
    const undo = clearQueue()
    addToQueueEnd(part('2'))
    undo()
    expect(queue.value.map(({ id, playlistKey }) => [id, playlistKey]))
      .toEqual([['a', undefined], ['bili:av1', '1'], ['bili:av1', '2']])
  })

  it('stands on the song that plays now when it changed after clearing', () => {
    const { clearQueue, context } = editing()
    const undo = clearQueue()
    context.currentTrack.value = track('c')
    undo()
    expect(context.queueIndex.value).toBe(2)
  })

  it.each([{ blocked: true }, { blocksLocal: true }])('keeps the queue when the room does not let it start: %o', room => {
    const { playAll, shufflePlay, queue, queueEpoch, localPlaylistIdFor } = editing(room)
    expect(playAll([track('x'), track('y')], 'y', undefined, 'playlist')).toBe(false)
    expect(shufflePlay([track('x'), track('y')], 'playlist')).toBe(false)
    expect(queue.value.map(item => item.id)).toEqual(['a', 'b', 'c'])
    expect(queueEpoch.value).toBe(0)
    expect(localPlaylistIdFor(track('x'))).toBeNull()
  })

  it('tells whether a list took over', () => {
    const { playAll, shufflePlay } = editing()
    expect([playAll([track('x')]), shufflePlay([track('x')]), playAll([]), shufflePlay([])]).toEqual([true, true, false, false])
  })
})

describe('createSleepTimer', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    vi.setSystemTime(0)
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  it('counts down and pauses through local safety when the time is up', async () => {
    const pause = vi.fn(async () => {})
    const timer = createSleepTimer(pause)
    timer.startSleepTimer(1)
    expect(timer.sleepTimerMode.value).toBe('countdown')
    expect(timer.sleepRemainingSeconds.value).toBe(60)
    await vi.advanceTimersByTimeAsync(30_000)
    expect(timer.sleepRemainingSeconds.value).toBe(30)
    expect(pause).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(30_000)
    expect(pause).toHaveBeenCalledWith('local_safety')
    expect(timer.sleepTimerMode.value).toBeNull()
    expect(vi.getTimerCount()).toBe(0)
  })

  it('marks end-of-track mode with a sentinel and cancels a running countdown', () => {
    const timer = createSleepTimer(vi.fn(async () => {}))
    timer.startSleepTimer(5)
    timer.startSleepTimerEndOfTrack()
    expect(vi.getTimerCount()).toBe(0)
    expect(timer.sleepTimerMode.value).toBe('end_of_track')
    expect(timer.sleepRemainingSeconds.value).toBe(-1)
    timer.startSleepTimerEndOfQueue()
    expect(timer.sleepTimerMode.value).toBe('end_of_queue')
    timer.cancelSleepTimer()
    expect(timer.sleepTimerMode.value).toBeNull()
    expect(timer.sleepRemainingSeconds.value).toBe(0)
  })
})
