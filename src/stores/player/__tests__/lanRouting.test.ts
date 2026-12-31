import { afterEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import type { RepeatMode, TrackInfo } from '@/types/track'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import { createLanAdoption, createLanRouting, effectivePlaybackRate, type LocalQueueActions } from '../lanRouting'
import { setLanTakeover, type LanTakeoverHandlers } from '../lanTakeover'

const track = (id: string, extra: Partial<TrackInfo> = {}): TrackInfo => ({
  id, title: id, artist: 'A', album: '', durationMs: 1000, coverUrl: '', audioUrl: '', source: 'netease', ...extra,
} as TrackInfo)

function localActions(): LocalQueueActions {
  const resolved = () => vi.fn(() => Promise.resolve())
  return {
    next: resolved(), previous: resolved(), addToQueueNext: vi.fn(), addToQueueEnd: vi.fn(), playAll: vi.fn(() => false),
    addTracksToQueueNext: vi.fn(() => Promise.resolve(null)),
    shufflePlay: vi.fn(() => false), playQueueItem: resolved(), moveQueueItem: vi.fn(() => false), removeFromQueue: vi.fn(),
    clearQueue: vi.fn(), toggleRepeatMode: resolved(), toggleShuffle: resolved(), cyclePlayMode: resolved(),
  }
}

function lanHandlers() {
  const keys = ['toggle', 'pause', 'suspend', 'resume', 'seek', 'next', 'previous', 'playTrack', 'playQueue', 'playQueueItem',
    'addNext', 'addAllNext', 'addEnd', 'move', 'remove', 'clear', 'setMode', 'persistedSession'] as const
  return Object.fromEntries(keys.map(key => [key, vi.fn()])) as unknown as { [K in keyof LanTakeoverHandlers]: ReturnType<typeof vi.fn> }
}

function setup(repeat: RepeatMode = 'off', shuffle = false) {
  const local = localActions()
  const repeatMode = ref<RepeatMode>(repeat)
  const shuffleEnabled = ref(shuffle)
  return { local, routing: createLanRouting(local, { repeatMode, shuffleEnabled }), repeatMode, shuffleEnabled }
}

afterEach(() => setLanTakeover(null))

describe('lan routing', () => {
  it('runs the local queue actions with their original arguments when no room owns playback', async () => {
    const { local, routing } = setup()
    const tracks = [track('a')]
    await routing.next(true, 'remote_sync')
    await routing.previous('remote_sync')
    routing.addToQueueNext(tracks[0])
    routing.addToQueueEnd(tracks[0])
    expect(routing.playAll(tracks, 'a', 'k', 'p')).toBe(false)
    expect(routing.shufflePlay(tracks, 'p')).toBe(false)
    await routing.playQueueItem(2, 'remote_sync')
    expect(routing.moveQueueItem(0, 1, tracks)).toBe(false)
    routing.removeFromQueue(3)
    routing.clearQueue()
    await routing.toggleRepeatMode()
    await routing.toggleShuffle()
    await routing.cyclePlayMode()
    expect(local.next).toHaveBeenCalledWith(true, 'remote_sync')
    expect(local.previous).toHaveBeenCalledWith('remote_sync')
    expect(local.playAll).toHaveBeenCalledWith(tracks, 'a', 'k', 'p')
    expect(local.shufflePlay).toHaveBeenCalledWith(tracks, 'p')
    expect(local.playQueueItem).toHaveBeenCalledWith(2, 'remote_sync')
    expect(local.moveQueueItem).toHaveBeenCalledWith(0, 1, tracks)
    expect(local.removeFromQueue).toHaveBeenCalledWith(3)
    for (const action of ['addToQueueNext', 'addToQueueEnd', 'clearQueue', 'toggleRepeatMode', 'toggleShuffle', 'cyclePlayMode'] as const) {
      expect(local[action]).toHaveBeenCalledOnce()
    }
  })

  it('turns queue actions into room requests while a room owns playback', async () => {
    const { local, routing } = setup()
    const lan = lanHandlers()
    setLanTakeover(lan)
    const tracks = [track('a', { playlistKey: 'x' }), track('b', { playlistKey: 'y' }), track('b', { playlistKey: 'z' })]
    await routing.next()
    await routing.previous()
    routing.addToQueueNext(tracks[0])
    routing.addToQueueEnd(tracks[1])
    const stillWanted = () => false
    routing.addToQueueEnd(tracks[2], stillWanted)
    expect(routing.playAll(tracks, 'b', 'z')).toBe(true)
    routing.playAll(tracks, 'b')
    routing.playAll(tracks, 'missing')
    await routing.playQueueItem(2)
    expect(routing.moveQueueItem(0, 2)).toBe(true)
    routing.removeFromQueue(1)
    // 房间的队列清掉后本机恢复不了，不给撤销
    expect(routing.clearQueue()).toBeNull()
    expect(lan.next).toHaveBeenCalledOnce()
    expect(lan.previous).toHaveBeenCalledOnce()
    expect(lan.addNext).toHaveBeenCalledWith(tracks[0])
    expect(lan.addEnd.mock.calls).toEqual([[tracks[1]], [tracks[2], stillWanted]])
    expect(lan.playQueue.mock.calls.map(call => call[1])).toEqual([2, 1, 0])
    expect(lan.playQueueItem).toHaveBeenCalledWith(2)
    expect(lan.move).toHaveBeenCalledWith(0, 2)
    expect(lan.remove).toHaveBeenCalledWith(1)
    expect(lan.clear).toHaveBeenCalledOnce()
    expect(Object.values(local).every(fn => (fn as ReturnType<typeof vi.fn>).mock.calls.length === 0)).toBe(true)
  })

  it('hands over a selection without repeats, to the room or to the own queue', async () => {
    const { local, routing } = setup()
    const [first, second, again] = [track('a'), track('b'), track('a', { playlistKey: 'x' })]
    await routing.addTracksToQueueNext([first, second, again])
    expect(local.addTracksToQueueNext).toHaveBeenCalledWith([first, second])
    const lan = lanHandlers()
    setLanTakeover(lan)
    await routing.addTracksToQueueNext([second, first, second])
    expect(lan.addAllNext).toHaveBeenCalledWith([second, first])
    expect(local.addTracksToQueueNext).toHaveBeenCalledOnce()
  })

  it('keeps every chosen part of a Bilibili video', async () => {
    const { local, routing } = setup()
    const part = (cid: number) => track('bilibili:7', { source: 'bilibili', album: `Bilibili|${cid}|BV1` })
    const parts = [part(1), part(2)]
    await routing.addTracksToQueueNext([...parts, part(1)])
    expect(local.addTracksToQueueNext).toHaveBeenCalledWith(parts)
  })

  it('shuffles a copy of the tracks for the room and ignores empty lists', () => {
    const { routing } = setup()
    const lan = lanHandlers()
    setLanTakeover(lan)
    const tracks = ['a', 'b', 'c', 'd'].map(id => track(id))
    expect(routing.shufflePlay([])).toBe(false)
    expect(routing.shufflePlay(tracks)).toBe(true)
    expect(lan.playQueue).toHaveBeenCalledOnce()
    const [sent, index] = lan.playQueue.mock.calls[0]
    expect(index).toBe(0)
    expect(sent).not.toBe(tracks)
    expect([...sent].map((item: TrackInfo) => item.id).sort()).toEqual(['a', 'b', 'c', 'd'])
  })

  it.each([
    ['off', false, ['all', false], ['all', false], ['off', true]],
    ['all', false, ['one', false], ['one', false], ['all', true]],
    ['one', false, ['off', false], ['off', true], ['one', true]],
    ['off', true, ['all', true], ['off', false], ['off', false]],
  ] as const)('asks the room for the next mode from %s/%s', async (repeat, shuffle, toggled, cycled, shuffleToggled) => {
    const { routing } = setup(repeat, shuffle)
    const lan = lanHandlers()
    setLanTakeover(lan)
    await routing.toggleRepeatMode()
    await routing.cyclePlayMode()
    await routing.toggleShuffle()
    expect(lan.setMode.mock.calls).toEqual([[...toggled], [...cycled], [...shuffleToggled]])
  })

  it('keeps normal speed in a room and clamps the local rate otherwise', () => {
    expect(effectivePlaybackRate(1.5, null)).toBe(1.5)
    expect(effectivePlaybackRate(3, 2)).toBe(4)
    expect(effectivePlaybackRate(0.05, null)).toBe(0.1)
    setLanTakeover(lanHandlers())
    expect(effectivePlaybackRate(1.5, 1.2)).toBe(1)
  })
})

describe('lan adoption', () => {
  function core(current: TrackInfo | null = null, playing = false) {
    return {
      queue: ref<TrackInfo[]>([]), queueEpoch: ref(0), queueIndex: ref(0), queueSelectionNeedsPlayback: ref(true), nextQueueOffset: ref<0 | 1>(0),
      repeatMode: ref<RepeatMode>('off'), shuffleEnabled: ref(false),
      shuffleBag: ref([9]), shuffleHistory: ref<number[]>([]), shuffleFuture: ref<number[]>([]),
      currentTrack: ref<TrackInfo | null>(current), durationMs: ref(0), hasPlaybackSession: ref(false),
      isLoadingAudio: ref(true), isPlaying: ref(playing),
    }
  }
  function hooks() {
    return {
      setRenderedPosition: vi.fn(), commitBackendPosition: vi.fn(), adoptGeneration: vi.fn(),
      markNeedsReload: vi.fn(), publishMetadata: vi.fn(), startClock: vi.fn(), stopClock: vi.fn(),
    }
  }
  const tracks = ['a', 'b', 'c', 'd'].map(id => track(id, { durationMs: id.charCodeAt(0) }))

  it('shows the room queue in play order and starts the clock on a new playing track', () => {
    const state = core(track('z'))
    const hook = hooks()
    createLanAdoption(state, hook).adoptLanPlayback({
      tracks, index: 2, playing: true, repeat: 'all', shuffle: true, generation: 5, positionMs: 1500,
    })
    expect(state.queue.value).toEqual(tracks)
    expect(state.queueIndex.value).toBe(2)
    // 进房前移出队列留下的「选中项还没播过」不能带进房间，否则房间里的进度都按 0 保存
    expect(state.queueSelectionNeedsPlayback.value).toBe(false)
    expect(state.nextQueueOffset.value).toBe(1)
    expect(state.repeatMode.value).toBe('all')
    expect(state.shuffleBag.value).toEqual([])
    expect(state.shuffleHistory.value).toEqual([0, 1])
    expect(state.shuffleFuture.value).toEqual([3])
    expect(state.currentTrack.value).toEqual(tracks[2])
    expect(state.durationMs.value).toBe(99)
    expect(state.hasPlaybackSession.value).toBe(true)
    expect(state.isLoadingAudio.value).toBe(false)
    expect(hook.setRenderedPosition).toHaveBeenCalledWith(1500)
    expect(hook.adoptGeneration).toHaveBeenCalledWith(5, loadedPlaybackTrackKey(tracks[2]!))
    expect(hook.commitBackendPosition).toHaveBeenCalledWith(1500)
    expect(hook.startClock).toHaveBeenCalledOnce()
    expect(hook.markNeedsReload).not.toHaveBeenCalled()
    expect(hook.publishMetadata).toHaveBeenCalledWith(tracks[2])
  })

  it('counts a room queue as replaced only when a different list took over', () => {
    const state = core()
    const { adoptLanPlayback } = createLanAdoption(state, hooks())
    const adopt = (ids: string[], replaced = false) => {
      adoptLanPlayback({ tracks: ids.map(id => track(id)), index: 0, playing: false, repeat: 'off', shuffle: false, generation: null, replaced })
      return state.queueEpoch.value
    }
    expect(adopt(['a', 'b', 'c'])).toBe(0)
    expect(adopt(['c', 'a', 'b', 'd'])).toBe(0)
    expect(adopt(['a'])).toBe(0)
    expect(adopt(['x', 'y'])).toBe(1)
    // 本机点了同一批歌、或其中几首重新播放：对比看不出来，按请求算
    expect(adopt(['x', 'y'], true)).toBe(2)
    expect(adopt(['y'], true)).toBe(3)
  })

  it('keeps the running clock for the same playing track and only swaps the entry', () => {
    const state = core(track('b', { title: 'old' }), true)
    const hook = hooks()
    createLanAdoption(state, hook).adoptLanPlayback({
      tracks, index: 1, playing: true, repeat: 'off', shuffle: false, generation: null, positionMs: 400,
    })
    expect(state.currentTrack.value).toEqual(tracks[1])
    expect(state.shuffleHistory.value).toEqual([])
    expect(state.shuffleFuture.value).toEqual([])
    expect(hook.setRenderedPosition).not.toHaveBeenCalled()
    expect(hook.commitBackendPosition).not.toHaveBeenCalled()
    expect(hook.adoptGeneration).not.toHaveBeenCalled()
    expect(hook.startClock).not.toHaveBeenCalled()
    expect(hook.publishMetadata).not.toHaveBeenCalled()
  })

  it('keeps a current track that is not in the queue, as after clearing the local queue', () => {
    const state = core(null)
    const hook = hooks()
    const kept = track('k')
    createLanAdoption(state, hook).adoptLanPlayback({
      tracks: [], index: -1, current: kept, playing: false, repeat: 'off', shuffle: false, generation: null, positionMs: 900, detached: true,
    })
    expect(state.currentTrack.value).toEqual(kept)
    expect(state.queueIndex.value).toBe(-1)
    expect(state.hasPlaybackSession.value).toBe(true)
    expect(hook.markNeedsReload).toHaveBeenCalledWith(true)
    expect(hook.setRenderedPosition).toHaveBeenCalledWith(900)
  })

  it('clears the player for an empty room and marks a detached engine for reload', () => {
    const state = core(track('a'), true)
    const hook = hooks()
    const { adoptLanPlayback } = createLanAdoption(state, hook)
    adoptLanPlayback({ tracks: [], index: -1, playing: false, repeat: 'off', shuffle: true, generation: 3, detached: true })
    expect(state.currentTrack.value).toBeNull()
    expect(state.queueIndex.value).toBe(-1)
    expect(state.shuffleHistory.value).toEqual([])
    expect(state.durationMs.value).toBe(0)
    expect(state.hasPlaybackSession.value).toBe(false)
    expect(hook.setRenderedPosition).toHaveBeenCalledWith(0)
    expect(hook.adoptGeneration).toHaveBeenCalledWith(3, null)
    expect(hook.markNeedsReload).toHaveBeenCalledWith(false)
    expect(hook.stopClock).toHaveBeenCalledOnce()
    expect(hook.publishMetadata).not.toHaveBeenCalled()

    adoptLanPlayback({ tracks, index: 0, playing: false, repeat: 'off', shuffle: false, generation: 4, positionMs: 0, detached: true })
    expect(hook.markNeedsReload).toHaveBeenLastCalledWith(true)
    expect(hook.commitBackendPosition).toHaveBeenCalledWith(0)
  })
})
