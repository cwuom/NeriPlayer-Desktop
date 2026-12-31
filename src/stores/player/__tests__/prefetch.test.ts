import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive, ref } from 'vue'
import { playbackPrefetchManager } from '@/modules/playback/playbackPrefetch'
import { createPlaybackPrefetch } from '@/stores/player/prefetch'
import { deferred, flushPromises, type Deferred } from '@/stores/__tests__/storeTestUtils'
import type { RepeatMode, TrackInfo } from '@/types/track'

const mocks = vi.hoisted(() => ({
  invoke: null as null | ((command: string, args?: Record<string, unknown>) => Promise<unknown>),
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.invoke!(command, args),
}))

function track(id: number): TrackInfo {
  return {
    id: `netease:${id}`, title: `song-${id}`, artist: 'artist', album: 'album',
    durationMs: 180_000, coverUrl: '', audioUrl: '', source: 'netease',
  }
}

function setup(ids: number[], index = 0) {
  const queue = ref(ids.map(track))
  const ctx: Parameters<typeof createPlaybackPrefetch>[0] = {
    settings: reactive({
      neteaseQuality: 'exhigh', qqMusicQuality: 'high', biliQuality: 'high', youtubeQuality: 'high',
      youtubePlaybackSource: 'automatic', neteaseAutoSourceSwitch: false, neteaseLocalSourceFallback: false,
    }),
    queue,
    queueIndex: ref(index),
    nextQueueOffset: ref<0 | 1>(1),
    repeatMode: ref<RepeatMode>('off'),
    shuffleEnabled: ref(false),
    shuffleBag: ref<number[]>([]),
    shuffleFuture: ref<number[]>([]),
    durationMs: ref(0),
    currentTrack: ref<TrackInfo | null>(queue.value[index] ?? null),
    queueSkips: () => (place: number) => skippedIds.has(queue.value[place].id),
    upcomingShuffled: () => [...ctx.shuffleFuture.value].reverse().concat(ctx.shuffleBag.value),
  } as unknown as Parameters<typeof createPlaybackPrefetch>[0]
  return { ctx, ...createPlaybackPrefetch(ctx) }
}

/** 切歌时会跳过的歌 */
const skippedIds = new Set<string>()
let cacheLookups: Deferred<boolean>[]

beforeEach(() => {
  cacheLookups = []
  skippedIds.clear()
  mocks.invoke = async (command) => {
    expect(command).toBe('has_cached_audio')
    const lookup = deferred<boolean>()
    cacheLookups.push(lookup)
    return lookup.promise
  }
})

describe('maybePrefetchNext', () => {
  it('lets only the latest call retarget the next-track prefetch', async () => {
    const retarget = vi.spyOn(playbackPrefetchManager, 'prefetchNext').mockImplementation(() => {})
    const { ctx, maybePrefetchNext } = setup([1, 2, 3])

    maybePrefetchNext()
    ctx.queue.value = [track(1), track(3), track(2)]
    maybePrefetchNext()
    // 新调用的缓存查询先回来；旧调用晚到时不能把目标撤回改队列前的那首
    cacheLookups[1].resolve(false)
    await flushPromises()
    cacheLookups[0].resolve(false)
    await flushPromises()

    expect(retarget.mock.calls.map(([tracks]) => tracks.map(item => item.id))).toEqual([['netease:3']])
  })

  it('prefetches the song that took the place of a removed one', async () => {
    const retarget = vi.spyOn(playbackPrefetchManager, 'prefetchNext').mockImplementation(() => {})
    const { ctx, maybePrefetchNext } = setup([2, 3])
    ctx.nextQueueOffset.value = 0

    maybePrefetchNext()
    cacheLookups[0].resolve(false)
    await flushPromises()

    expect(retarget.mock.calls.map(([tracks]) => tracks.map(item => item.id))).toEqual([['netease:2']])
  })

  it('retargets to nothing when the next track is fully cached or there is none', async () => {
    const retarget = vi.spyOn(playbackPrefetchManager, 'prefetchNext').mockImplementation(() => {})
    const { ctx, maybePrefetchNext } = setup([1, 2])

    maybePrefetchNext()
    cacheLookups[0].resolve(true)
    await flushPromises()
    ctx.repeatMode.value = 'one'
    maybePrefetchNext()

    expect(retarget.mock.calls.map(([tracks]) => tracks)).toEqual([[], []])
    expect(cacheLookups).toHaveLength(1)
  })
})

describe('nextPrefetchTracks with songs that will be skipped', () => {
  const upcoming = ({ nextPrefetchTracks }: ReturnType<typeof setup>) => nextPrefetchTracks().map(item => item.id)

  it('looks past them, around the end only with repeat all', () => {
    const state = setup([1, 2, 3, 4], 1)
    skippedIds.add('netease:3')
    expect(upcoming(state)).toEqual(['netease:4'])
    skippedIds.add('netease:4')
    expect(upcoming(state)).toEqual([])
    state.ctx.repeatMode.value = 'all'
    expect(upcoming(state)).toEqual(['netease:1'])
    // 只剩正在放的这首能播时不用预取
    skippedIds.add('netease:1')
    expect(upcoming(state)).toEqual([])
  })

  it('follows the shuffled order', () => {
    const state = setup([1, 2, 3, 4])
    state.ctx.shuffleEnabled.value = true
    state.ctx.shuffleFuture.value = [2]
    state.ctx.shuffleBag.value = [3, 1]
    skippedIds.add('netease:3').add('netease:4')
    expect(upcoming(state)).toEqual(['netease:2'])
  })
})
