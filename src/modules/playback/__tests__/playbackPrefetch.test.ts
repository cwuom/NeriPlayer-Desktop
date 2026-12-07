import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { PLAYBACK_PREFETCH_RETRY_COUNT, PlaybackPrefetchManager } from '@/modules/playback/playbackPrefetch'
import type { PlaybackFailureKind } from '@/modules/playback/playbackFailure'
import {
  PlaybackUrlResolver,
  playbackPrefetchCacheId,
  type PlaybackResolution,
  type PlaybackResolveOptions,
  type PlaybackSourceSettings,
  type ResolvedPlaybackSource,
} from '@/modules/playback/playbackSource'

const invokeMock = vi.hoisted(() =>
  vi.fn<(command: string, args?: Record<string, unknown>) => Promise<unknown>>(),
)

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))

const settings: PlaybackSourceSettings = {
  neteaseQuality: 'exhigh',
  qqMusicQuality: 'high',
  biliQuality: 'high',
  youtubeQuality: 'high',
}

function remoteTrack(id: number): TrackInfo {
  return {
    id: `netease:${id}`,
    title: `song-${id}`,
    artist: 'artist',
    album: 'album',
    durationMs: 180_000,
    coverUrl: '',
    audioUrl: '',
    source: 'netease',
  }
}

const localTrack: TrackInfo = {
  id: 'local:/music/a.flac',
  title: 'local',
  artist: 'artist',
  album: 'album',
  durationMs: 180_000,
  coverUrl: '',
  audioUrl: '/music/a.flac',
  source: 'local',
}

function success(track: TrackInfo): ResolvedPlaybackSource {
  return {
    type: 'success',
    url: `https://cdn.example/${track.id}.mp3`,
    candidateUrls: [],
    cacheKey: playbackPrefetchCacheId(track, settings),
    source: 'netease',
    qualityKey: 'exhigh',
  }
}

interface Deferred<T> {
  promise: Promise<T>
  resolve: (value: T) => void
  reject: (reason: unknown) => void
}

function deferred<T>(): Deferred<T> {
  let resolve: (value: T) => void = () => {}
  let reject: (reason: unknown) => void = () => {}
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

/** 只替换 resolve，其余行为保持真实 PlaybackUrlResolver */
class FakeResolver extends PlaybackUrlResolver {
  readonly calls: TrackInfo[] = []
  readonly options: PlaybackResolveOptions[] = []

  constructor(private readonly impl: (track: TrackInfo) => Promise<PlaybackResolution>) {
    super()
  }

  override resolve(
    track: TrackInfo,
    _settings?: PlaybackSourceSettings,
    options: PlaybackResolveOptions = {},
  ): Promise<PlaybackResolution> {
    this.calls.push(track)
    this.options.push(options)
    return this.impl(track)
  }
}

function failure(failureKind: PlaybackFailureKind): PlaybackResolution {
  return { type: 'failure', message: failureKind, retryable: failureKind !== 'definitive', failureKind }
}

function immediateResolver(): FakeResolver {
  return new FakeResolver(async track => success(track))
}

async function settle(): Promise<void> {
  await new Promise<void>(resolve => setTimeout(resolve, 0))
}

describe('PlaybackPrefetchManager', () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'] })
    vi.setSystemTime(new Date('2026-01-01T00:00:00Z'))
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it('caches a successful resolution that can be taken exactly once', async () => {
    const manager = new PlaybackPrefetchManager()
    const resolver = immediateResolver()
    const track = remoteTrack(1)

    manager.prefetch(track, settings, resolver)
    await settle()

    expect(manager.take(track, settings)).toEqual(success(track))
    expect(manager.take(track, settings)).toBeNull()
  })

  it('never resolves local tracks', async () => {
    const manager = new PlaybackPrefetchManager()
    const resolver = immediateResolver()

    manager.prefetch(localTrack, settings, resolver)
    await settle()

    expect(resolver.calls).toHaveLength(0)
    expect(manager.take(localTrack, settings)).toBeNull()
  })

  it('shares one in-flight resolution between repeated prefetch calls', async () => {
    const manager = new PlaybackPrefetchManager()
    const pending = deferred<PlaybackResolution>()
    const resolver = new FakeResolver(() => pending.promise)
    const track = remoteTrack(2)

    manager.prefetch(track, settings, resolver)
    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(1)

    pending.resolve(success(track))
    await settle()
    expect(manager.take(track, settings)?.url).toBe(success(track).url)
  })

  it('skips resolving again while a fresh entry is cached and refreshes after it expires', async () => {
    const manager = new PlaybackPrefetchManager(1_000)
    const resolver = immediateResolver()
    const track = remoteTrack(3)

    manager.prefetch(track, settings, resolver)
    await settle()
    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(1)

    vi.advanceTimersByTime(1_000)
    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(2)
  })

  it('returns nothing for an entry whose TTL has elapsed', async () => {
    const manager = new PlaybackPrefetchManager(5_000)
    const track = remoteTrack(4)
    manager.prefetch(track, settings, immediateResolver())
    await settle()

    vi.advanceTimersByTime(4_999)
    expect(manager.take(track, settings)).not.toBeNull()

    manager.prefetch(track, settings, immediateResolver())
    await settle()
    vi.advanceTimersByTime(5_000)
    expect(manager.take(track, settings)).toBeNull()
  })

  it('yields to a track that is already being played', async () => {
    const manager = new PlaybackPrefetchManager()
    const resolver = immediateResolver()
    const track = remoteTrack(5)

    manager.replacePlaybackDemand(playbackPrefetchCacheId(track, settings))
    manager.prefetch(track, settings, resolver)
    await settle()
    expect(resolver.calls).toHaveLength(0)

    manager.replacePlaybackDemand(null)
    manager.prefetch(track, settings, resolver)
    await settle()
    expect(resolver.calls).toHaveLength(1)
    expect(manager.take(track, settings)).not.toBeNull()
  })

  it('discards an in-flight result when playback starts demanding the same track', async () => {
    const manager = new PlaybackPrefetchManager()
    const pending = deferred<PlaybackResolution>()
    const track = remoteTrack(6)
    manager.prefetch(track, settings, new FakeResolver(() => pending.promise))

    manager.replacePlaybackDemand(playbackPrefetchCacheId(track, settings))
    pending.resolve(success(track))
    await settle()

    expect(manager.take(track, settings)).toBeNull()
  })

  it('releases the previous demand when playback moves to another track', async () => {
    const manager = new PlaybackPrefetchManager()
    const first = remoteTrack(7)
    const second = remoteTrack(8)
    const resolver = immediateResolver()

    manager.replacePlaybackDemand(playbackPrefetchCacheId(first, settings))
    manager.replacePlaybackDemand(playbackPrefetchCacheId(second, settings))
    manager.prefetch(first, settings, resolver)
    manager.prefetch(second, settings, resolver)
    await settle()

    expect(resolver.calls.map(track => track.id)).toEqual([first.id])
  })

  it('does not cache failures and allows retrying after a rejected resolution', async () => {
    const manager = new PlaybackPrefetchManager()
    const track = remoteTrack(9)
    const failing = new FakeResolver(async () => ({
      type: 'failure',
      message: 'network',
      retryable: true,
    }))
    manager.prefetch(track, settings, failing)
    await settle()
    expect(manager.take(track, settings)).toBeNull()

    const rejecting = new FakeResolver(() => Promise.reject(new Error('boom')))
    manager.prefetch(track, settings, rejecting)
    await settle()
    expect(manager.take(track, settings)).toBeNull()

    const working = immediateResolver()
    manager.prefetch(track, settings, working)
    await settle()
    expect(working.calls).toHaveLength(1)
    expect(manager.take(track, settings)).not.toBeNull()
  })

  it('drops a stale in-flight result after clearForTrack without disturbing the newer job', async () => {
    const manager = new PlaybackPrefetchManager()
    const track = remoteTrack(10)
    const stale = deferred<PlaybackResolution>()
    const fresh = deferred<PlaybackResolution>()
    const queue = [stale, fresh]
    const resolver = new FakeResolver(() => {
      const next = queue.shift()
      if (!next) throw new Error('unexpected resolve call')
      return next.promise
    })

    manager.prefetch(track, settings, resolver)
    manager.clearForTrack(track, settings)
    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(2)

    stale.resolve({ ...success(track), url: 'https://cdn.example/stale.mp3' })
    await settle()
    expect(manager.take(track, settings)).toBeNull()

    // 旧任务结束不能清掉新任务的在途标记
    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(2)

    fresh.resolve({ ...success(track), url: 'https://cdn.example/fresh.mp3' })
    await settle()
    expect(manager.take(track, settings)?.url).toBe('https://cdn.example/fresh.mp3')
  })

  it('clears cached entries and in-flight jobs for every track', async () => {
    const manager = new PlaybackPrefetchManager()
    const cached = remoteTrack(11)
    const inFlight = remoteTrack(12)
    const pending = deferred<PlaybackResolution>()
    manager.prefetch(cached, settings, immediateResolver())
    await settle()
    manager.prefetch(inFlight, settings, new FakeResolver(() => pending.promise))

    manager.clear()
    pending.resolve(success(inFlight))
    await settle()

    expect(manager.take(cached, settings)).toBeNull()
    expect(manager.take(inFlight, settings)).toBeNull()
  })

  it('evicts the oldest entry once the capacity is reached', async () => {
    const manager = new PlaybackPrefetchManager(60_000, 2)
    const tracks = [remoteTrack(21), remoteTrack(22), remoteTrack(23)]
    const resolver = immediateResolver()
    for (const track of tracks) {
      manager.prefetch(track, settings, resolver)
      await settle()
    }

    expect(manager.take(tracks[0], settings)).toBeNull()
    expect(manager.take(tracks[1], settings)).not.toBeNull()
    expect(manager.take(tracks[2], settings)).not.toBeNull()
  })

  it('keeps at least one entry even when constructed with a non-positive capacity', async () => {
    const manager = new PlaybackPrefetchManager(60_000, 0)
    const track = remoteTrack(41)
    manager.prefetch(track, settings, immediateResolver())
    await settle()

    expect(manager.take(track, settings)).not.toBeNull()
  })

  it('prefetches every remote track in a window and skips local ones', async () => {
    const manager = new PlaybackPrefetchManager()
    const resolver = immediateResolver()
    const window = [remoteTrack(51), localTrack, remoteTrack(52)]

    manager.prefetchWindow(window, settings, resolver)
    await settle()

    expect(resolver.calls.map(track => track.id)).toEqual(['netease:51', 'netease:52'])
    expect(manager.take(window[0], settings)).not.toBeNull()
    expect(manager.take(window[2], settings)).not.toBeNull()
  })

  it('resolves with a one-retry budget', async () => {
    const manager = new PlaybackPrefetchManager()
    const resolver = immediateResolver()

    manager.prefetch(remoteTrack(61), settings, resolver)
    manager.prefetchNext([remoteTrack(62)], settings, resolver)
    await settle()

    expect(PLAYBACK_PREFETCH_RETRY_COUNT).toBe(1)
    expect(resolver.options.map(options => options.retryCount)).toEqual([1, 1])
  })

  it('remembers a definitive refusal until it expires without ever handing it out', async () => {
    const manager = new PlaybackPrefetchManager(1_000)
    const track = remoteTrack(63)
    const resolver = new FakeResolver(async () => failure('definitive'))
    const prefetched = vi.fn()
    manager.onPrefetched = prefetched

    manager.prefetch(track, settings, resolver)
    await settle()
    manager.prefetch(track, settings, resolver)
    manager.prefetchIntent(track, settings, resolver)
    manager.prefetchNext([track], settings, resolver)
    expect(resolver.calls).toHaveLength(1)

    // 播放取不走拒绝记录，它继续挡住重复预取
    expect(manager.take(track, settings)).toBeNull()
    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(1)
    expect(prefetched).not.toHaveBeenCalled()

    vi.advanceTimersByTime(1_000)
    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(2)
  })

  it('forgets nothing but definitive refusals and drops them with the track or on clear', async () => {
    const manager = new PlaybackPrefetchManager()
    const track = remoteTrack(64)
    let kind: PlaybackFailureKind = 'unconfirmed'
    const resolver = new FakeResolver(async () => failure(kind))

    manager.prefetch(track, settings, resolver)
    await settle()
    kind = 'transient'
    manager.prefetch(track, settings, resolver)
    await settle()
    kind = 'definitive'
    manager.prefetch(track, settings, resolver)
    await settle()
    expect(resolver.calls).toHaveLength(3)

    manager.clearForTrack(track, settings)
    manager.prefetch(track, settings, resolver)
    await settle()
    expect(resolver.calls).toHaveLength(4)
    manager.clear()
    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(5)
  })

  it('does not remember a refusal whose job was cleared while resolving', async () => {
    const manager = new PlaybackPrefetchManager()
    const track = remoteTrack(65)
    const pending = deferred<PlaybackResolution>()
    const resolver = new FakeResolver(() => pending.promise)

    manager.prefetch(track, settings, resolver)
    manager.clear()
    pending.resolve(failure('definitive'))
    await settle()

    manager.prefetch(track, settings, resolver)
    expect(resolver.calls).toHaveLength(2)
  })

  it('cancels the prefetch of a replaced next target but not the one playback now demands', async () => {
    const manager = new PlaybackPrefetchManager()
    const pending = deferred<PlaybackResolution>()
    const resolver = new FakeResolver(() => pending.promise)
    const [first, second, third] = [remoteTrack(71), remoteTrack(72), remoteTrack(73)]

    manager.prefetchNext([first], settings, resolver)
    manager.prefetchNext([second], settings, resolver)
    expect(resolver.calls.map(track => track.id)).toEqual([first.id, second.id])
    expect(resolver.options[0].shouldContinue?.(false)).toBe(false)
    expect(resolver.options[1].shouldContinue?.(false)).toBe(true)

    // 旧目标已成为当前播放：前台可能正要接管它，不撤
    manager.replacePlaybackDemand(playbackPrefetchCacheId(second, settings))
    manager.prefetchNext([third], settings, resolver)
    expect(resolver.options[1].shouldContinue?.(false)).toBe(true)

    pending.resolve(success(first))
    await settle()
    expect(manager.take(first, settings)).toBeNull()
  })

  it('an empty next window cancels the previous target but leaves jobs it did not start', async () => {
    const manager = new PlaybackPrefetchManager()
    const resolver = new FakeResolver(() => new Promise<PlaybackResolution>(() => {}))
    const [listed, next] = [remoteTrack(74), remoteTrack(75)]

    // 列表首屏预取发起的任务，续播目标指向它时只是复用
    manager.prefetchWindow([listed], settings, resolver)
    manager.prefetchNext([listed], settings, resolver)
    manager.prefetchNext([], settings, resolver)
    expect(resolver.calls).toHaveLength(1)
    expect(resolver.options[0].shouldContinue?.(false)).toBe(true)

    manager.prefetchNext([next], settings, resolver)
    manager.prefetchNext([], settings, resolver)
    expect(resolver.options[1].shouldContinue?.(false)).toBe(false)
  })
})

describe('playback joining an in-flight prefetch', () => {
  const refused = { url: null, bitrate: 0, format: 'mp3', unavailable_reason: 'no_permission' }
  const songUrlCalls = () => invokeMock.mock.calls.filter(([command]) => command === 'get_netease_song_url').length

  function joinPrefetch(track: TrackInfo, configured: PlaybackSourceSettings = settings) {
    const resolver = new PlaybackUrlResolver(() => Promise.resolve())
    const manager = new PlaybackPrefetchManager()
    manager.prefetch(track, configured, resolver)
    manager.replacePlaybackDemand(playbackPrefetchCacheId(track, configured))
    return { manager, playback: resolver.resolve(track, configured, { requestGeneration: 3 }) }
  }

  it('reuses a refusal the prefetch confirmed instead of running the quality cascade again', async () => {
    const gate = deferred<void>()
    invokeMock.mockImplementation(async (command) => {
      expect(command).toBe('get_netease_song_url')
      await gate.promise
      return refused
    })
    const track = remoteTrack(81)
    const { manager, playback } = joinPrefetch(track)
    gate.resolve()

    expect(await playback).toMatchObject({ type: 'failure', reason: 'no_permission', failureKind: 'definitive' })
    expect(songUrlCalls()).toBe(3)
    await settle()
    // 拒绝记录挡住之后的重复预取
    manager.replacePlaybackDemand(null)
    manager.prefetch(track, settings, new PlaybackUrlResolver(() => Promise.resolve()))
    await settle()
    expect(songUrlCalls()).toBe(3)
  })

  it('re-checks the local fallback before handing over a refusal', async () => {
    const localSettings = { ...settings, neteaseLocalSourceFallback: true }
    for (const scanned of [false, true]) {
      invokeMock.mockReset()
      const gate = deferred<void>()
      let localLookups = 0
      invokeMock.mockImplementation(async (command) => {
        if (command === 'get_netease_song_url') {
          await gate.promise
          return refused
        }
        expect(command).toBe('find_netease_local_sources')
        // 预取查本地时还没有匹配，之后扫描可能刚补上了文件
        return localLookups++ > 0 && scanned
          ? [{ id: 'local:match', url: '/music/match.flac', duration_ms: 180_000 }]
          : []
      })
      const { playback } = joinPrefetch(remoteTrack(82), localSettings)
      gate.resolve()

      const result = await playback
      expect(localLookups).toBe(2)
      expect(songUrlCalls()).toBe(3)
      if (scanned) expect(result).toMatchObject({ type: 'success', source: 'local', url: '/music/match.flac' })
      else expect(result).toMatchObject({ type: 'failure', failureKind: 'definitive' })
    }
  })

  it('re-resolves with the full budget when the prefetch gave up on a transient failure', async () => {
    const gate = deferred<void>()
    let calls = 0
    invokeMock.mockImplementation(async (_command, args) => {
      calls++
      if (calls === 1) await gate.promise
      // 预取连同 1 次重试都失败，起播按自己的预算再解析
      if (calls <= 2) throw new Error('Network error: timed out')
      return { url: `https://audio.example/${String(args?.songId)}.mp3`, bitrate: 320_000, format: 'mp3', level: 'exhigh' }
    })
    const { playback } = joinPrefetch(remoteTrack(83))
    gate.resolve()

    expect(await playback).toMatchObject({ type: 'success', url: 'https://audio.example/83.mp3' })
    expect(calls).toBe(3)
  })

  it('re-resolves an unconfirmed refusal instead of inheriting the prefetch verdict', async () => {
    const autoSettings = { ...settings, neteaseAutoSourceSwitch: true }
    const gate = deferred<void>()
    let searches = 0
    invokeMock.mockImplementation(async (command) => {
      if (command === 'get_netease_song_url') {
        await gate.promise
        return refused
      }
      expect(command).toBe('find_netease_bili_sources')
      searches++
      return []
    })
    const { playback } = joinPrefetch(remoteTrack(84), autoSettings)
    gate.resolve()

    expect(await playback).toMatchObject({ type: 'failure', reason: 'no_permission', failureKind: 'unconfirmed' })
    // 预取两轮、起播自己再两轮，B 站换源每轮都重新搜
    expect(songUrlCalls()).toBe(12)
    expect(searches).toBe(4)
  })
})
