// @vitest-environment happy-dom
// 用真实的 player store 和假引擎，验证播放失败、播不出声、队列走到头这些情况下播放器不会卡死或张冠李戴
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { PlaybackResolution } from '@/modules/playback/playbackSource'
import type { TrackInfo } from '@/types/track'

const TRACK_MS = 20_000

type Args = Record<string, unknown>
type Listener = (event: { payload: unknown }) => void

const host = vi.hoisted(() => ({
  invoke: (_command: string, _args?: Args): Promise<unknown> => Promise.resolve(null),
  listeners: new Map<string, Set<Listener>>(),
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Args) => host.invoke(command, args),
  isTauri: () => true,
  convertFileSrc: (path: string) => path,
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: async () => {},
  listen: async (name: string, handler: Listener) => {
    const handlers = host.listeners.get(name) ?? new Set()
    host.listeners.set(name, handlers.add(handler))
    return () => handlers.delete(handler)
  },
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

class Engine {
  /** 打不开的地址 */
  broken = new Set<string>()
  /** 能打开但一直没有数据的地址 */
  silent = new Set<string>()
  loads: string[] = []
  commands: string[] = []
  playing = false
  private current = 0
  private loaded: number | null = null
  private progresses = true
  private ended = false
  private position = 0
  private since = 0
  private transition = 0

  private positionMs() {
    const elapsed = this.playing && this.progresses ? Date.now() - this.since : 0
    return Math.min(TRACK_MS, this.position + elapsed)
  }

  async invoke(command: string, args: Args = {}): Promise<unknown> {
    this.commands.push(command)
    switch (command) {
      case 'begin_playback_request':
        this.current = args.requestGeneration as number
        return null
      case 'play_file':
      case 'play_url_streaming':
      case 'play_url_fast': {
        const address = (args.path ?? args.url) as string
        this.loads.push(address)
        if (this.broken.has(address)) throw new Error('cannot open')
        Object.assign(this, {
          loaded: args.requestGeneration, playing: true, ended: false, progresses: !this.silent.has(address),
          position: args.startPositionMs ?? 0, since: Date.now(),
        })
        this.transition++
        return TRACK_MS
      }
      case 'pause':
      case 'resume':
        this.position = this.positionMs()
        this.since = Date.now()
        this.playing = command === 'resume'
        return null
      case 'has_cached_audio':
        return false
      default:
        return null
    }
  }

  tick() {
    if (this.loaded === null || this.loaded !== this.current) return
    if (this.playing && this.positionMs() >= TRACK_MS) {
      Object.assign(this, { position: TRACK_MS, playing: false, ended: true })
    }
    const payload = {
      positionMs: this.positionMs(), durationMs: TRACK_MS, requestGeneration: this.loaded,
      endedTransition: this.ended ? this.transition : null,
    }
    for (const handler of host.listeners.get('player:position') ?? []) handler({ payload })
  }
}

function localTrack(id: string): TrackInfo {
  return {
    id: `local:${id}`, title: id, artist: 'artist', album: '', durationMs: TRACK_MS, coverUrl: '',
    audioUrl: file(id), source: 'local',
  }
}

const file = (id: string) => `/music/${id}.flac`
const stream = (id: string) => `https://stream.test/${id}`

function onlineTrack(id: string): TrackInfo {
  return {
    id: `netease:${id}`, title: id, artist: 'artist', album: '', durationMs: TRACK_MS, coverUrl: '',
    audioUrl: '', source: 'netease',
  }
}

let engine: Engine
let ticker: ReturnType<typeof setInterval>
let player: ReturnType<typeof import('@/stores/player').usePlayerStore>

/** 失败与重试计数是模块级状态，每个用例都重新加载模块 */
async function openPlayer() {
  vi.resetModules()
  host.listeners.clear()
  setActivePinia(createPinia())
  const { playbackUrlResolver } = await import('@/modules/playback/playbackSource')
  vi.spyOn(playbackUrlResolver, 'resolve').mockImplementation(async (track): Promise<PlaybackResolution> => ({
    type: 'success', url: stream(track.title), candidateUrls: [], cacheKey: track.id,
    source: 'netease', qualityKey: 'exhigh',
  }))
  const { useSettingsStore } = await import('@/stores/settings')
  useSettingsStore().crossfadeNext = false
  const { usePlayerStore } = await import('@/stores/player')
  player = usePlayerStore()
  player.initEvents()
  await vi.advanceTimersByTimeAsync(0)
}

const titles = (tracks: string[]) => tracks.map(address => address.replace(/^.*\/|\.flac$/g, ''))

beforeEach(async () => {
  vi.useFakeTimers()
  const values = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
    removeItem: (key: string) => { values.delete(key) },
  })
  engine = new Engine()
  host.invoke = (command, args) => engine.invoke(command, args)
  ticker = setInterval(() => engine.tick(), 250)
  await openPlayer()
})

afterEach(() => {
  clearInterval(ticker)
  vi.unstubAllGlobals()
  vi.useRealTimers()
})

describe('streams that load but never play', () => {
  it('retries twice and then moves on to the next song', async () => {
    engine.silent.add(stream('a'))
    await player.playAll([onlineTrack('a'), onlineTrack('b')])
    await vi.advanceTimersByTimeAsync(30_000)

    expect(titles(engine.loads)).toEqual(['a', 'a', 'a', 'b'])
    expect(player.currentTrack?.title).toBe('b')
    expect(player.isPlaying).toBe(true)
  })

  it('gives a song its full retries again when the user picks it again', async () => {
    engine.silent.add(stream('a'))
    await player.playAll([onlineTrack('a'), onlineTrack('b')])
    await vi.advanceTimersByTimeAsync(30_000)
    engine.loads = []
    await player.playAll([onlineTrack('a'), onlineTrack('b')])
    await vi.advanceTimersByTimeAsync(30_000)

    expect(titles(engine.loads)).toEqual(['a', 'a', 'a', 'b'])
  })

  it('stops after too many silent songs instead of cycling the queue forever', async () => {
    const ids = ['a', 'b', 'c']
    ids.forEach(id => engine.silent.add(stream(id)))
    await player.playAll(ids.map(onlineTrack))
    player.repeatMode = 'all'
    await vi.advanceTimersByTimeAsync(10 * 60_000)
    const loads = engine.loads.length
    expect(player.isPlaying).toBe(false)
    expect(engine.playing).toBe(false)

    await vi.advanceTimersByTimeAsync(10 * 60_000)
    expect(engine.loads).toHaveLength(loads)
  })

  it('forgets earlier failures once a song really plays', async () => {
    const ids = Array.from({ length: 20 }, (_, index) => `${index}`)
    ids.filter((_, index) => index % 2 === 0).forEach(id => engine.silent.add(stream(id)))
    await player.playAll(ids.map(onlineTrack))
    // 模拟的时间很长，播到最后一首就停；慢机器上也可能要十几秒
    for (let minute = 0; minute < 20 && engine.loads.at(-1) !== stream('19'); minute++) {
      await vi.advanceTimersByTimeAsync(60_000)
    }

    // 共 10 首播不出声，但中间都隔着正常播完的歌，不该触发连续失败熔断
    expect(player.currentTrack?.title).toBe('19')
    expect(titles(engine.loads).at(-1)).toBe('19')
  }, 60_000)
})

describe('a song that fails to load', () => {
  it.each(['togglePlayPause', 'resume'] as const)('is loaded again by %s', async (command) => {
    engine.broken.add(file('b'))
    await player.playAll([localTrack('a')])
    await vi.advanceTimersByTimeAsync(5_000)
    await player.playAll([localTrack('b')])
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.playError).toBeTruthy()
    expect(player.isPlaying).toBe(false)
    // 上一首的会话不能在后台继续算播放中
    expect(engine.playing).toBe(false)

    engine.broken.clear()
    engine.loads = []
    await player[command]()
    await vi.advanceTimersByTimeAsync(2_000)
    expect(engine.loads).toEqual([file('b')])
    expect(player.isPlaying).toBe(true)
    expect(player.positionMs).toBeGreaterThan(1_000)
  })
})

describe('repeat all at the end of the queue', () => {
  it('replays the only song when shuffle is on', async () => {
    await player.playAll([localTrack('a')])
    player.repeatMode = 'all'
    player.toggleShuffle()
    await vi.advanceTimersByTimeAsync(TRACK_MS + 5_000)

    expect(engine.loads).toEqual([file('a'), file('a')])
    expect(player.isPlaying).toBe(true)
    expect(engine.playing).toBe(true)
  })

  it('stops when the queue was cleared while playing', async () => {
    await player.playAll([localTrack('a'), localTrack('b')])
    player.repeatMode = 'all'
    player.clearQueue()
    await vi.advanceTimersByTimeAsync(TRACK_MS + 5_000)

    expect(engine.loads).toEqual([file('a')])
    expect(player.isPlaying).toBe(false)
  })
})

describe('removing the song that is playing', () => {
  beforeEach(async () => {
    await player.playAll(['a', 'b', 'c'].map(localTrack))
  })

  it('continues with the song that followed it', async () => {
    player.removeFromQueue(0)
    expect(player.queue.map(item => item.title)).toEqual(['b', 'c'])
    await vi.advanceTimersByTimeAsync(TRACK_MS + 2_000)
    expect(player.currentTrack?.title).toBe('b')
    // 之后恢复正常前进
    await vi.advanceTimersByTimeAsync(TRACK_MS + 1_000)
    expect(player.currentTrack?.title).toBe('c')
  })

  it('also plays the following song on a manual next', async () => {
    player.removeFromQueue(0)
    await player.next()
    expect(player.currentTrack?.title).toBe('b')
  })

  it('plays a Play Next song before the one that followed', async () => {
    player.removeFromQueue(0)
    player.addToQueueNext(localTrack('d'))
    player.addToQueueNext(localTrack('e'))
    // 选中项始终是接下来要播的那首
    expect(player.currentTrack?.title).toBe('e')
    await vi.advanceTimersByTimeAsync(5 * (TRACK_MS + 2_000))
    expect(titles(engine.loads)).toEqual(['a', 'e', 'd', 'b', 'c'])
  })

  it('moves a queued song to the front on Play Next', async () => {
    player.removeFromQueue(0)
    player.addToQueueNext(localTrack('c'))
    expect(player.queue.map(item => item.title)).toEqual(['c', 'b'])
    await player.next()
    await player.next()
    expect(titles(engine.loads)).toEqual(['a', 'c', 'b'])
  })

  it('honors Play Next when shuffle is on', async () => {
    player.toggleShuffle()
    player.removeFromQueue(0)
    player.addToQueueNext(localTrack('d'))
    await player.next()
    expect(player.currentTrack?.title).toBe('d')
  })

  it('plays the only song left before the queue ends', async () => {
    player.removeFromQueue(2)
    player.removeFromQueue(0)
    await vi.advanceTimersByTimeAsync(TRACK_MS + 2_000)
    expect(player.currentTrack?.title).toBe('b')
    expect(player.isPlaying).toBe(true)
  })

  it('stops after the last song was removed instead of repeating an earlier one', async () => {
    await player.playQueueItem(2)
    player.removeFromQueue(2)
    await vi.advanceTimersByTimeAsync(TRACK_MS + 2_000)
    expect(player.isPlaying).toBe(false)
    expect(titles(engine.loads)).toEqual(['a', 'c'])
  })
})

it('does not let a restricted room member toggle playback', async () => {
  await player.playAll([localTrack('a')])
  await vi.advanceTimersByTimeAsync(2_000)
  const { useListenTogetherStore } = await import('@/stores/listenTogether')
  const room = useListenTogetherStore()
  room.roomId = 'ABC234'
  room.role = 'listener'
  room.$patch({ roomState: { roomStatus: 'controller_offline' } })
  expect(room.localControlRestriction).toBe('controller_offline')
  engine.commands = []

  await player.togglePlayPause()
  expect(player.isPlaying).toBe(true)
  expect(engine.commands).not.toContain('pause')

  // 跟随房间的同步不受限制
  await player.togglePlayPause('remote_sync')
  expect(player.isPlaying).toBe(false)
})
