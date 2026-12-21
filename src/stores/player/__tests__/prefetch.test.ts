import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive, ref } from 'vue'
import { playbackPrefetchManager } from '@/modules/playback/playbackPrefetch'
import { createPlaybackPrefetch } from '@/stores/player/prefetch'
import type { PlayerCoreState } from '@/stores/player/types'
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
  const ctx = {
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
  } as unknown as PlayerCoreState
  return { ctx, ...createPlaybackPrefetch(ctx) }
}

let cacheLookups: Deferred<boolean>[]

beforeEach(() => {
  cacheLookups = []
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
