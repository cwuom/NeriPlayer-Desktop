// @vitest-environment happy-dom
// 用真实的 player store 和假引擎，验证播放失败、播不出声、队列走到头这些情况下播放器不会卡死或张冠李戴
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { PlaybackResolution } from '@/modules/playback/playbackSource'
import type { TrayPlaybackState } from '@/modules/playback/playerState'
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
  /** 服务器拒绝按范围读取的地址 */
  forbidden = new Set<string>()
  /** 能打开但一直没有数据的地址 */
  silent = new Set<string>()
  /** 是否每首歌都有完整缓存 */
  cached = false
  loads: string[] = []
  commands: string[] = []
  playing = false
  seekDelayMs = 0
  seekFails = false
  loadDelayMs = 0
  startPositions: number[] = []
  private current = 0
  private loaded: number | null = null
  private progresses = true
  private ended = false
  private position = 0
  private since = 0
  private transition = 0

  private start(generation: unknown, position: unknown, progresses = true) {
    Object.assign(this, { loaded: generation, playing: true, ended: false, progresses, position: position ?? 0, since: Date.now() })
    this.transition++
  }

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
        this.startPositions.push(args.startPositionMs as number ?? 0)
        if (this.loadDelayMs) await new Promise(resolve => setTimeout(resolve, this.loadDelayMs))
        if (this.broken.has(address)) throw new Error('cannot open')
        this.start(args.requestGeneration, args.startPositionMs, !this.silent.has(address))
        return TRACK_MS
      }
      case 'play_cached_audio_candidates': {
        if (!this.cached) return null
        const request = args.request as { requestGeneration: number; startPositionMs: number }
        this.loads.push('cache')
        this.startPositions.push(request.startPositionMs)
        this.start(request.requestGeneration, request.startPositionMs)
        return { source: 'netease', qualityKey: 'exhigh', durationMs: TRACK_MS }
      }
      case 'pause':
      case 'resume':
        this.position = this.positionMs()
        this.since = Date.now()
        this.playing = command === 'resume'
        return null
      case 'get_player_state':
        return { is_playing: this.playing, position_ms: this.positionMs(), duration_ms: TRACK_MS }
      case 'seek': {
        const refused = this.forbidden.has(this.loads[this.loads.length - 1])
        await new Promise(resolve => setTimeout(resolve, this.seekDelayMs))
        if (refused) throw new Error('remote range request forbidden')
        if (this.seekFails) throw new Error('seek timed out')
        Object.assign(this, { position: args.positionMs, since: Date.now() })
        return null
      }
      case 'has_cached_audio':
        return this.cached
      default:
        return null
    }
  }

  tick() {
    if (this.loaded === null || this.loaded !== this.current) return
    if (this.playing && this.positionMs() >= TRACK_MS) {
      Object.assign(this, { position: TRACK_MS, playing: false, ended: true })
    }
    // 与后端一致：暂停在开头时不推送位置
    if (!this.playing && !this.ended && this.positionMs() === 0) return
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

function serverTrack(id: string): TrackInfo {
  return {
    id: `subsonic:v1:11111111-1111-4111-8111-111111111111:${id}`, title: id, artist: 'artist', album: '',
    durationMs: TRACK_MS, coverUrl: '', audioUrl: '', source: 'subsonic',
  }
}

let engine: Engine
let ticker: ReturnType<typeof setInterval>
let player: ReturnType<typeof import('@/stores/player').usePlayerStore>

/** 失败与重试计数是模块级状态，每个用例都重新加载模块；给了 saved 就是从托盘重建的页面 */
async function openPlayer(saved?: TrayPlaybackState) {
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
  if (saved) {
    const userData = await import('@/modules/persistence/userData')
    vi.spyOn(userData, 'preloadedUserData').mockReturnValue({
      playbackState: JSON.parse(localStorage.getItem('neri:player-state') ?? 'null'),
      trayRestore: { snapshot: { playback: saved }, loadedGeneration: null, positionMs: 0, durationMs: 0, isPlaying: false, ended: false },
      history: { recent: [] }, lyricOffsets: {}, migrated: { playbackState: true, history: true, lyricOffsets: true, dislikedSongs: true },
    } as never)
  }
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
  it('stays stopped when play is pressed with nothing in the queue', async () => {
    await player.togglePlayPause()
    expect(player.isPlaying).toBe(false)
    expect(engine.commands).not.toContain('resume')
  })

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

  it('plays a whole selection next, and starts it when nothing is queued', async () => {
    expect(await player.addTracksToQueueNext([localTrack('d'), localTrack('c')])).toEqual({ added: 2, refused: 0 })
    await vi.advanceTimersByTimeAsync(4 * (TRACK_MS + 2_000))
    expect(titles(engine.loads)).toEqual(['a', 'd', 'c', 'b'])

    while (player.queue.length > 0) player.removeFromQueue(0)
    engine.loads.length = 0
    expect(await player.addTracksToQueueNext([localTrack('e'), localTrack('b')])).toEqual({ added: 2, refused: 0 })
    await vi.advanceTimersByTimeAsync(1_000)
    expect(titles(engine.loads)).toEqual(['e'])
    expect(player.queue.map(item => item.title)).toEqual(['e', 'b'])
  })

  it('plays a selection in its own order when it starts an empty shuffled queue', async () => {
    while (player.queue.length > 0) player.removeFromQueue(0)
    player.toggleShuffle()
    engine.loads.length = 0
    const chosen = ['e', 'g', 'f', 'h', 'b', 'd', 'c']
    await player.addTracksToQueueNext(chosen.map(name => localTrack(name)))
    await vi.advanceTimersByTimeAsync(chosen.length * (TRACK_MS + 2_000))
    expect(titles(engine.loads).slice(0, chosen.length)).toEqual(chosen)
  })

  it('tells the room at once when songs are put next, and only when the queue changed', async () => {
    const { useListenTogetherStore } = await import('@/stores/listenTogether')
    const report = vi.spyOn(useListenTogetherStore(), 'reportQueueReorder').mockImplementation(() => {})
    await player.addTracksToQueueNext([localTrack('d'), localTrack('e')])
    expect(report).toHaveBeenCalledTimes(1)
    player.addToQueueNext(localTrack('f'))
    expect(report).toHaveBeenCalledTimes(2)
    await player.addTracksToQueueNext([player.currentTrack!])
    expect(report).toHaveBeenCalledTimes(2)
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

describe('playing a selection next in an online room', () => {
  async function enterRoom(role: 'controller' | 'listener') {
    const { useListenTogetherStore } = await import('@/stores/listenTogether')
    const room = useListenTogetherStore()
    room.roomId = 'ABC234'
    room.role = role
    return room
  }

  it('leaves out songs the others cannot play and those the room has no place for', async () => {
    const queued = Array.from({ length: 1_999 }, (_, index) => onlineTrack(`q${index}`))
    await player.playAll(queued)
    await vi.advanceTimersByTimeAsync(1_000)
    await enterRoom('controller')

    const result = await player.addTracksToQueueNext([onlineTrack('x'), localTrack('mine'), onlineTrack('y')])
    expect(result).toEqual({ added: 1, refused: 2 })
    expect(player.queue).toHaveLength(2_000)
    expect(player.queue[1].title).toBe('x')
  })

  it('starts an empty queue with no more songs than the room can hold', async () => {
    await enterRoom('controller')
    const chosen = Array.from({ length: 2_003 }, (_, index) => onlineTrack(`s${index}`))
    expect(await player.addTracksToQueueNext(chosen)).toEqual({ added: 2_000, refused: 3 })
    expect(player.queue).toHaveLength(2_000)
    await vi.advanceTimersByTimeAsync(1_000)
    expect(titles(engine.loads)).toEqual(['s0'])
  })

  it('changes nothing for a member without control', async () => {
    await player.playAll([onlineTrack('a')])
    await vi.advanceTimersByTimeAsync(1_000)
    const room = await enterRoom('listener')
    room.$patch({ roomState: { roomStatus: 'controller_offline' } })

    expect(await player.addTracksToQueueNext([onlineTrack('x')])).toBeNull()
    expect(player.queue.map(item => item.title)).toEqual(['a'])
  })
})

describe('seeking while paused', () => {
  beforeEach(async () => {
    await player.playAll([onlineTrack('a'), onlineTrack('b')])
    await vi.advanceTimersByTimeAsync(3_000)
    await player.pause()
    engine.forbidden.add(stream('a'))
  })

  it('stays paused when the address has to be renewed, and resumes from the target', async () => {
    await player.seekTo(12_000)
    await vi.advanceTimersByTimeAsync(5_000)
    expect(player.isPlaying).toBe(false)
    expect(engine.loads).toEqual([stream('a')])
    expect(player.positionMs).toBe(12_000)

    // 又拖了一次，仍然不出声，也不再拿失效的地址去试
    const attempts = engine.commands.filter(command => command === 'seek').length
    await player.seekTo(15_000)
    await vi.advanceTimersByTimeAsync(5_000)
    expect(engine.commands.filter(command => command === 'seek')).toHaveLength(attempts)
    expect(player.positionMs).toBe(15_000)

    const { playbackUrlResolver } = await import('@/modules/playback/playbackSource')
    vi.mocked(playbackUrlResolver.resolve).mockClear()
    await player.togglePlayPause()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.isPlaying).toBe(true)
    expect(engine.loads).toHaveLength(2)
    expect(engine.startPositions[1]).toBe(15_000)
    // 必须要求新地址；照旧解析可能又拿到缓存里那条失效的
    expect(vi.mocked(playbackUrlResolver.resolve)).toHaveBeenCalledWith(
      expect.objectContaining({ title: 'a' }), expect.anything(), expect.objectContaining({ forceRefresh: true }),
    )
  })

  it('starts the next song from its beginning when the renewed one is removed instead', async () => {
    await player.seekTo(12_000)
    await vi.advanceTimersByTimeAsync(1_000)
    player.removeFromQueue(0)
    expect(player.currentTrack?.title).toBe('b')
    await player.togglePlayPause()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.loads).toEqual([stream('a'), stream('b')])
    expect(engine.startPositions[1]).toBe(0)
  })

  it('starts the replacement where it was dragged to, without the old song\'s renewal', async () => {
    const { playbackUrlResolver: resolver } = await import('@/modules/playback/playbackSource')
    const invalidate = vi.spyOn(resolver, 'invalidate')
    await player.seekTo(12_000)
    await vi.advanceTimersByTimeAsync(1_000)
    // 等换地址时原来的直链已作废，不能再分享给一起听的听众，也不能从解析缓存里又拿出来
    expect(invalidate).toHaveBeenCalledWith(expect.objectContaining({ title: 'a' }), expect.anything())
    expect(player.getCurrentStreamUrl()).toBeNull()
    expect(player.getCurrentStreamUrls()).toEqual([])
    player.removeFromQueue(0)
    expect(player.positionMs).toBe(0)
    await player.seekTo(8_000)
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.positionMs).toBe(8_000)
    const { playbackUrlResolver } = await import('@/modules/playback/playbackSource')
    vi.mocked(playbackUrlResolver.resolve).mockClear()
    await player.togglePlayPause()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.loads).toEqual([stream('a'), stream('b')])
    expect(engine.startPositions[1]).toBe(8_000)
    expect(vi.mocked(playbackUrlResolver.resolve)).not.toHaveBeenCalledWith(
      expect.anything(), expect.anything(), expect.objectContaining({ forceRefresh: true }),
    )
  })

  it.each([
    ['keeps that position while other songs leave the queue', () => player.removeFromQueue(1), 'b', 8_000],
    // 「下一首播放」把选中的换成了 d，它没被拖动过
    ['does not hand that position to another song', () => player.addToQueueNext(onlineTrack('d')), 'd', 0],
    ['does not hand that position to a selection either', () => player.addTracksToQueueNext([onlineTrack('d'), onlineTrack('e')]), 'd', 0],
  ])('%s', async (_, change, selected, startMs) => {
    await player.seekTo(12_000)
    await vi.advanceTimersByTimeAsync(1_000)
    player.addToQueueEnd(onlineTrack('c'))
    player.removeFromQueue(0)
    await player.seekTo(8_000)
    await change()
    expect(player.currentTrack?.title).toBe(selected)
    expect(player.positionMs).toBe(startMs)
    await player.togglePlayPause()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.loads).toEqual([stream('a'), stream(selected)])
    expect(engine.startPositions[1]).toBe(startMs)
  })

  it('keeps playing from the target when the song was playing', async () => {
    await player.resume()
    await player.seekTo(12_000)
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.isPlaying).toBe(true)
    expect(engine.startPositions).toEqual([0, 12_000])
  })

  it('forgets the renewal once another song starts', async () => {
    await player.seekTo(12_000)
    await vi.advanceTimersByTimeAsync(1_000)
    await player.next()
    await vi.advanceTimersByTimeAsync(2_000)
    expect(player.currentTrack?.title).toBe('b')
    expect(player.positionMs).toBeGreaterThan(1_000)
    await player.pause()
    // 上一首留下的换地址不能让这一首的拖动也去重新装载
    const seeks = engine.commands.filter(command => command === 'seek').length
    await player.seekTo(20_000)
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.commands.filter(command => command === 'seek')).toHaveLength(seeks + 1)
    await player.resume()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.loads).toEqual([stream('a'), stream('b')])
  })
})

describe('switching the audio quality', () => {
  const heard = () => engine.commands.filter(command => /^(play_|crossfade_|resume)/.test(command))

  beforeEach(async () => {
    await player.playAll([onlineTrack('a'), onlineTrack('b')])
    await vi.advanceTimersByTimeAsync(6_000)
  })

  it('makes no sound while paused, and resumes from the same position with a new address', async () => {
    await player.pause()
    const pausedAt = player.positionMs
    expect(pausedAt).toBeGreaterThan(5_000)
    engine.commands = []
    await player.replayWithQuality()
    await vi.advanceTimersByTimeAsync(5_000)
    expect(heard()).toEqual([])
    expect(engine.playing).toBe(false)
    expect(player.isPlaying).toBe(false)
    expect(player.isLoadingAudio).toBe(false)
    expect(player.positionMs).toBe(pausedAt)

    const { playbackUrlResolver } = await import('@/modules/playback/playbackSource')
    vi.mocked(playbackUrlResolver.resolve).mockClear()
    await player.togglePlayPause()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.isPlaying).toBe(true)
    // 继续的不能是后端还装着的旧音质
    expect(engine.loads).toEqual([stream('a'), stream('a')])
    expect(engine.startPositions[1]).toBe(pausedAt)
    expect(vi.mocked(playbackUrlResolver.resolve)).toHaveBeenCalledWith(
      expect.objectContaining({ title: 'a' }), expect.anything(), expect.objectContaining({ forceRefresh: true }),
    )
  })

  it('starts from where the paused song was dragged to after the switch', async () => {
    await player.pause()
    await player.replayWithQuality()
    await player.seekTo(12_000)
    await vi.advanceTimersByTimeAsync(5_000)
    expect(engine.loads).toHaveLength(1)
    await player.resume()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.startPositions).toEqual([0, 12_000])
  })

  it.each([
    ['keeps the dragged position when that seek fails after the switch', true, 12_000],
    ['still goes back to the real position when a seek fails without a switch', false, 6_000],
  ])('%s', async (_, switches, expected) => {
    await player.pause()
    engine.seekDelayMs = 1_000
    engine.seekFails = true
    await player.seekTo(12_000)
    if (switches) await player.replayWithQuality()
    await vi.advanceTimersByTimeAsync(2_000)
    expect(player.positionMs).toBe(expected)
    await player.resume()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.startPositions).toEqual(switches ? [0, 12_000] : [0])
  })

  // 缓存按新选的音质建键，不会放回旧音质；取流刚失败过（例如断网），有缓存就先播
  it('may play the cached copy of the new quality once fetching it has failed', async () => {
    player.removeFromQueue(1)
    await player.pause()
    await player.replayWithQuality()
    engine.broken.add(stream('a'))
    engine.cached = true
    engine.loads = []
    await player.resume()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.isPlaying).toBe(false)
    expect(engine.loads).not.toContain('cache')
    await player.resume()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.loads.at(-1)).toBe('cache')
    expect(player.isPlaying).toBe(true)
  })

  it('drops the parameters of the old stream but keeps the qualities on offer', async () => {
    const qualityOptions = [{ key: 'high', label: 'high' }, { key: 'low', label: 'low' }]
    await player.pause()
    player.audioInfo = { source: 'netease', qualityKey: 'high', qualityLabel: 'high', bitrate: 320, codec: 'flac', qualityOptions }
    player.isPlayingFromCache = true
    await player.replayWithQuality()
    expect(player.audioInfo).toEqual({ source: 'netease', qualityOptions })
    expect(player.isPlayingFromCache).toBe(false)
  })

  it('ignores the actual quality of the old cached copy when it is looked up too late', async () => {
    const memory = await import('@/modules/playback/playedQualityMemory')
    let found!: (played: { qualityKey: string; bitrateKbps: number }) => void
    vi.spyOn(memory, 'recallPlayedQuality').mockReturnValue(new Promise(resolve => { found = resolve }))
    engine.cached = true
    await player.next()
    await vi.advanceTimersByTimeAsync(2_000)
    expect(player.isPlayingFromCache).toBe(true)
    await player.pause()
    await player.replayWithQuality()
    found({ qualityKey: 'standard', bitrateKbps: 128 })
    await vi.advanceTimersByTimeAsync(0)
    expect(player.audioInfo?.qualityKey).toBeUndefined()
    expect(player.audioInfo?.bitrate).toBeUndefined()
  })

  it('shows the actual quality of a cached copy that keeps playing', async () => {
    const memory = await import('@/modules/playback/playedQualityMemory')
    vi.spyOn(memory, 'recallPlayedQuality').mockResolvedValue({ qualityKey: 'standard', bitrateKbps: 128 })
    engine.cached = true
    await player.next()
    await vi.advanceTimersByTimeAsync(2_000)
    expect(player.audioInfo).toMatchObject({ qualityKey: 'standard', bitrate: 128 })
  })

  it.each([
    ['skips the cached copy after the page was rebuilt from the tray', true, stream('a')],
    ['still uses the cached copy after a rebuild without a switch', false, 'cache'],
  ])('%s', async (_, switches, expected) => {
    await player.pause()
    const pausedAt = player.positionMs
    if (switches) await player.replayWithQuality()
    const saved = { ...player.trayPlaybackState(), generation: null }
    await player.flushPlayerState()
    await openPlayer(saved)
    expect(player.currentTrack?.title).toBe('a')
    engine.cached = true
    engine.loads = []
    engine.startPositions = []
    await player.togglePlayPause()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.loads).toEqual([expected])
    expect(engine.startPositions).toEqual([pausedAt])
  })

  it('makes no sound for a room member without control', async () => {
    await player.pause()
    const { useListenTogetherStore } = await import('@/stores/listenTogether')
    const room = useListenTogetherStore()
    room.roomId = 'ABC234'
    room.role = 'listener'
    room.$patch({ roomState: { roomStatus: 'controller_offline' } })
    engine.commands = []
    await player.replayWithQuality()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(heard()).toEqual([])
    expect(engine.playing).toBe(false)
  })

  it('leaves the paused song loaded when the selected one has not played yet', async () => {
    await player.pause()
    const pausedAt = player.positionMs
    player.removeFromQueue(0)
    expect(player.currentTrack?.title).toBe('b')
    engine.commands = []
    await player.replayWithQuality()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(heard()).toEqual([])
    expect(player.positionMs).toBe(pausedAt)
  })

  it('keeps playing a song that left the queue instead of jumping into the next one', async () => {
    player.removeFromQueue(0)
    expect(player.currentTrack?.title).toBe('b')
    await player.replayWithQuality()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.loads).toEqual([stream('a')])
    expect(engine.playing).toBe(true)
    expect(player.isPlaying).toBe(true)
    expect(player.positionMs).toBeGreaterThan(6_000)

    // 轮到下一首时从头播
    await vi.advanceTimersByTimeAsync(TRACK_MS)
    expect(engine.loads).toEqual([stream('a'), stream('b')])
    expect(engine.startPositions).toEqual([0, 0])
  })

  it('switches right away while playing', async () => {
    await player.replayWithQuality()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.isPlaying).toBe(true)
    expect(engine.playing).toBe(true)
    expect(engine.loads).toEqual([stream('a'), stream('a')])
    expect(engine.startPositions[1]).toBeGreaterThan(5_000)
    expect(player.positionMs).toBeGreaterThan(6_000)
  })
})

describe('seeking while a song loads', () => {
  it('does not bring back the earlier song when its seek fails after the user moved on', async () => {
    engine.loadDelayMs = 1_000
    engine.seekDelayMs = 5_000
    engine.forbidden.add(stream('a'))
    void player.playAll([onlineTrack('a'), onlineTrack('b')])
    await vi.advanceTimersByTimeAsync(500)
    await player.seekTo(9_000)
    // a 装载完，正在等这次跳转的结果；这时换到 b，b 又要装载一会儿
    await vi.advanceTimersByTimeAsync(5_000)
    expect(engine.commands).toContain('seek')
    void player.next()
    await vi.advanceTimersByTimeAsync(700)
    expect(player.currentTrack?.title).toBe('b')
    expect(player.isLoadingAudio).toBe(true)
    expect(player.positionMs).toBe(0)
  })

  it('stays paused when the pause arrives while that seek is still running', async () => {
    engine.loadDelayMs = 1_000
    engine.seekDelayMs = 3_000
    void player.playAll([onlineTrack('a'), onlineTrack('b')])
    await vi.advanceTimersByTimeAsync(500)
    await player.seekTo(9_000)
    await vi.advanceTimersByTimeAsync(1_000)
    expect(engine.commands).toContain('seek')
    await player.pause()
    await vi.advanceTimersByTimeAsync(20_000)
    expect(player.isLoadingAudio).toBe(false)
    expect(player.isPlaying).toBe(false)
    expect(engine.playing).toBe(false)
    expect(engine.loads).toHaveLength(1)

    await player.togglePlayPause()
    await vi.advanceTimersByTimeAsync(2_000)
    expect(player.isPlaying).toBe(true)
    expect(player.positionMs).toBeGreaterThan(9_000)
  })

  it('lets the progress clock rest after the load is cancelled', async () => {
    engine.loadDelayMs = 5_000
    void player.playAll([onlineTrack('a'), onlineTrack('b')])
    await vi.advanceTimersByTimeAsync(500)
    await player.seekTo(9_000)
    await player.pause()
    await vi.advanceTimersByTimeAsync(100)
    const frame = vi.spyOn(globalThis, 'requestAnimationFrame')
    await vi.advanceTimersByTimeAsync(3_000)
    expect(frame.mock.calls.length).toBeLessThan(5)
  })

  it('lets the progress clock rest when a paused song goes back to its beginning', async () => {
    await player.playAll(['a', 'b'].map(localTrack))
    await vi.advanceTimersByTimeAsync(2_000)
    await player.pause()
    await player.seekTo(0)
    await vi.advanceTimersByTimeAsync(100)
    const frame = vi.spyOn(globalThis, 'requestAnimationFrame')
    await vi.advanceTimersByTimeAsync(3_000)
    expect(player.positionMs).toBe(0)
    expect(frame.mock.calls.length).toBeLessThan(5)
  })

  it('lets the progress clock rest when nothing is loading', async () => {
    player.queue = ['a'].map(localTrack)
    player.currentTrack = localTrack('a')
    player.durationMs = TRACK_MS
    await player.seekTo(7_000)
    expect(player.positionMs).toBe(7_000)
    const frame = vi.spyOn(globalThis, 'requestAnimationFrame')
    await vi.advanceTimersByTimeAsync(3_000)
    expect(frame.mock.calls.length).toBeLessThan(5)
  })
})

describe('a cleared queue', () => {
  it('does not put the vanished slot into the shuffle history', async () => {
    await player.playAll(['a', 'b'].map(localTrack))
    player.clearQueue()
    player.addToQueueEnd(localTrack('c'))
    player.addToQueueEnd(localTrack('d'))
    await player.toggleShuffle()
    await player.next()
    await vi.advanceTimersByTimeAsync(1_000)
    const started = player.currentTrack?.title
    expect(['c', 'd']).toContain(started)
    await player.previous()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.currentTrack).toBeTruthy()
    expect(player.queueIndex).toBeGreaterThanOrEqual(0)
  })
})

describe('a music server that cannot be reached', () => {
  it('stays on the song instead of skipping through the queue, and plays it once the server is back', async () => {
    engine.broken.add(stream('a'))
    await player.playAll([serverTrack('a'), serverTrack('b')])
    await vi.advanceTimersByTimeAsync(60_000)
    expect(player.currentTrack?.title).toBe('a')
    expect(player.isPlaying).toBe(false)
    expect(engine.loads).not.toContain(stream('b'))

    engine.broken.clear()
    engine.loads = []
    await player.togglePlayPause()
    await vi.advanceTimersByTimeAsync(1_000)
    expect(titles(engine.loads)).toEqual(['a'])
    expect(player.isPlaying).toBe(true)
  })

  it('stops after its retries when the stream opens but stays silent', async () => {
    engine.silent.add(stream('a'))
    await player.playAll([serverTrack('a'), serverTrack('b')])
    await vi.advanceTimersByTimeAsync(60_000)
    expect(titles(engine.loads)).toEqual(['a', 'a', 'a'])
    expect(player.currentTrack?.title).toBe('a')
    expect(player.isPlaying).toBe(false)
  })
})

describe('a song removed while it plays', () => {
  const savedState = () => JSON.parse(localStorage.getItem('neri:player-state') ?? '{}')

  it('does not save its position for the song that follows', async () => {
    await player.playAll(['a', 'b'].map(localTrack))
    await vi.advanceTimersByTimeAsync(6_000)
    player.removeFromQueue(0)
    await vi.advanceTimersByTimeAsync(1_000)
    expect(player.currentTrack?.title).toBe('b')
    expect(savedState().positionMs).toBe(0)
  })
})

describe('songs the player may not play', () => {
  const answer = async (resolution: (track: TrackInfo) => PlaybackResolution | null) => {
    const { playbackUrlResolver } = await import('@/modules/playback/playbackSource')
    vi.spyOn(playbackUrlResolver, 'resolve').mockImplementation(async (track): Promise<PlaybackResolution> => resolution(track) ?? {
      type: 'success', url: stream(track.title), candidateUrls: [], cacheKey: track.id, source: 'netease', qualityKey: 'exhigh',
    })
  }

  it('goes on to the first one that needs no sign-in', async () => {
    await answer(track => (track.title === 'c' ? null : { type: 'requires_login' }))
    await player.playAll(['a', 'b', 'c'].map(onlineTrack))
    await vi.advanceTimersByTimeAsync(5_000)

    expect(titles(engine.loads)).toEqual(['c'])
    expect(player.isPlaying).toBe(true)
  })

  it('stops after one round when the whole queue needs a sign-in', async () => {
    await answer(() => ({ type: 'requires_login' }))
    await player.playAll(['a', 'b', 'c'].map(onlineTrack))
    player.repeatMode = 'all'
    await vi.advanceTimersByTimeAsync(60_000)

    expect(engine.loads).toEqual([])
    expect(player.isPlaying).toBe(false)
  })

  it('does what the mod of the song said', async () => {
    const told = (decision: 'skip' | 'stop'): PlaybackResolution =>
      ({ type: 'failure', message: 'no', retryable: false, reason: 'mod_refused', details: { decision, quiet: decision === 'skip' } })
    await answer(track => ({ a: told('skip'), c: told('stop') })[track.title] ?? null)
    await player.playAll(['a', 'b', 'c', 'd'].map(onlineTrack))
    await vi.advanceTimersByTimeAsync(5_000)
    expect(titles(engine.loads)).toEqual(['b'])

    await vi.advanceTimersByTimeAsync(TRACK_MS + 5_000)
    expect(titles(engine.loads)).toEqual(['b'])
    expect(player.currentTrack?.title).toBe('c')
    expect(player.isPlaying).toBe(false)
  })
})

describe('songs on the dislike list', () => {
  type Entry = import('@/modules/netease/dislikedArtists').DislikeEntry
  const disliked = (id: string, over: Partial<Entry> = {}): Entry => ({
    key: `netease:${id}`, kind: 'SONG', permanent: true, suppressCount: null, suppressUsed: 0, blockUntilMs: null,
    createdAtMs: 1, updatedAtMs: 1, title: null, subtitle: null, ...over,
  })
  const counted = (id: string, suppressCount: number, suppressUsed = 0) => disliked(id, { permanent: false, suppressCount, suppressUsed })
  const tracks = (...ids: string[]) => ids.map(onlineTrack)
  const playing = () => player.currentTrack?.title
  const settled = () => vi.advanceTimersByTimeAsync(1_000)
  const endOfSong = () => vi.advanceTimersByTimeAsync(TRACK_MS + 1_000)

  let outcomes: Array<{ rejected: string[], released: string[] }>

  async function dislike(...entries: Entry[]) {
    const { useDislikesStore } = await import('@/stores/heartbeat/dislikes')
    useDislikesStore().entries = entries
    await settled()
  }

  beforeEach(() => {
    outcomes = []
    host.invoke = async (command, args) => {
      if (command !== 'record_dislike_outcome') return engine.invoke(command, args)
      const { useDislikesStore } = await import('@/stores/heartbeat/dislikes')
      const keys = (entries: unknown) => (entries as Entry[]).map(({ key }) => key)
      outcomes.push({ rejected: keys(args?.rejected), released: keys(args?.released) })
      return { entries: useDislikesStore().entries, released: [] }
    }
  })

  it('are skipped at the end of a song and by both buttons', async () => {
    await dislike(disliked('b'), disliked('d'))
    player.playAll(tracks('a', 'b', 'c', 'd', 'e'))
    await endOfSong()
    expect(playing()).toBe('c')
    await player.next()
    expect(playing()).toBe('e')
    await player.previous()
    expect(playing()).toBe('c')
    expect(titles(engine.loads)).toEqual(['a', 'c', 'e', 'c'])
    expect(player.queue).toHaveLength(5)
  })

  it('still play when the user picks them, and are not cut off when marked', async () => {
    await dislike(disliked('b'))
    player.playAll(tracks('a', 'b', 'c'), 'netease:b')
    await settled()
    expect(playing()).toBe('b')
    await player.playQueueItem(2)
    await player.playQueueItem(1)
    expect(playing()).toBe('b')
    await dislike(disliked('b'), disliked('a'))
    expect([playing(), player.isPlaying]).toEqual(['b', true])
    player.repeatMode = 'one'
    await endOfSong()
    expect([playing(), player.isPlaying]).toEqual(['b', true])
  })

  it('are not what a whole list starts with, shuffled or not', async () => {
    await dislike(disliked('a'), disliked('b'))
    player.playAll(tracks('a', 'b', 'c'))
    await settled()
    expect(playing()).toBe('c')
    vi.spyOn(Math, 'random').mockReturnValue(0.99)
    player.shufflePlay(tracks('a', 'b', 'd', 'e'))
    await settled()
    expect(playing()).toBe('d')
    vi.mocked(Math.random).mockRestore()
  })

  it('are left out once when a selection starts an empty shuffled queue', async () => {
    await dislike(disliked('a'))
    while (player.queue.length > 0) player.removeFromQueue(0)
    player.toggleShuffle()
    await player.addTracksToQueueNext(tracks('a', 'b', 'c', 'd'))
    await settled()
    const heard = [playing()]
    for (let i = 0; i < 2; i++) { await endOfSong(); heard.push(playing()) }
    expect(heard).toEqual(['b', 'c', 'd'])
  })

  it('play as usual when the whole queue is on the list or the setting is off', async () => {
    await dislike(disliked('a'), disliked('b'))
    player.playAll(tracks('a', 'b'))
    await endOfSong()
    expect(titles(engine.loads)).toEqual(['a', 'b'])
    const { useSettingsStore } = await import('@/stores/settings')
    useSettingsStore().dislikeListInPlaybackEnabled = false
    player.playAll(tracks('c', 'b', 'd'))
    await endOfSong()
    expect(playing()).toBe('b')
  })

  it('end the queue when nothing else is left', async () => {
    await dislike(disliked('b'), counted('c', 3))
    player.playAll(tracks('a', 'b', 'c'))
    player.startSleepTimerEndOfQueue()
    await endOfSong()
    expect([playing(), player.isPlaying, player.sleepTimerMode]).toEqual(['a', false, null])
    // 排在最后的也算轮到过，不然它的次数永远用不完
    expect(outcomes).toEqual([{ rejected: ['netease:c'], released: [] }])
    player.repeatMode = 'all'
    player.playAll(tracks('a', 'b', 'c'))
    await endOfSong()
    expect(titles(engine.loads)).toEqual(['a', 'a', 'a'])
  })

  it('count one skip when passed on the way forward only', async () => {
    await dislike(counted('b', 2), counted('d', 1, 1))
    player.playAll(tracks('a', 'b', 'c', 'd'))
    await settled()
    expect(outcomes).toEqual([])
    await player.next()
    await player.previous()
    expect(outcomes).toEqual([{ rejected: ['netease:b'], released: [] }])
    await player.next()
    await player.next()
    expect(outcomes.slice(1)).toEqual([{ rejected: ['netease:b'], released: [] }, { rejected: [], released: ['netease:d'] }])
  })

  it('are skipped in the shuffled order, and going back keeps that order', async () => {
    await dislike(disliked('b'), disliked('d'))
    player.playAll(tracks('a', 'b', 'c', 'd', 'e'))
    await player.toggleShuffle()
    const heard = [playing()]
    for (let turn = 0; turn < 2; turn++) {
      await player.next()
      heard.push(playing())
    }
    expect([...heard].sort()).toEqual(['a', 'c', 'e'])
    await player.next()
    expect(playing()).toBe(heard[2])
    await player.previous()
    expect(playing()).toBe(heard[1])
    await player.next()
    expect(playing()).toBe(heard[2])
    player.repeatMode = 'all'
    await player.next()
    expect(['a', 'c', 'e'].filter(id => id !== heard[2])).toContain(playing())
  })

  it('are not picked after the current song is removed', async () => {
    await dislike(counted('b', 2))
    player.playAll(tracks('a', 'b', 'c'))
    await settled()
    player.removeFromQueue(0)
    expect(playing()).toBe('c')
    await settled()
    expect(outcomes).toEqual([{ rejected: ['netease:b'], released: [] }])
    await endOfSong()
    expect(titles(engine.loads)).toEqual(['a', 'c'])
  })

  it('are not among the songs still to come', async () => {
    const untilMs = Date.now() + 60_000
    await dislike(disliked('b'), disliked('e', { permanent: false, blockUntilMs: untilMs }))
    expect(player.remainingInQueue()).toBeNull()
    player.playAll(tracks('a', 'b', 'c', 'd', 'e'))
    await settled()
    expect(player.remainingInQueue()).toBe(2)
    await player.next()
    expect(player.remainingInQueue()).toBe(1)
    await player.toggleShuffle()
    // 随机播放时 a 又成了没播过的
    expect(player.remainingInQueue()).toBe(2)
    await player.pause()
    await vi.advanceTimersByTimeAsync(60_000)
    expect(player.remainingInQueue()).toBe(3)
  })

  it('all count as still to come when there is nothing else', async () => {
    await dislike(disliked('a'), disliked('b'), disliked('c'))
    player.playAll(tracks('a', 'b', 'c'))
    await settled()
    expect(player.remainingInQueue()).toBe(2)
  })

  it('are announced when their skips are used up and they play again', async () => {
    const back = { ...counted('b', 2, 2), title: 'b' }
    await dislike(back)
    const answer = host.invoke
    host.invoke = async (command, args) => {
      const result = await answer(command, args)
      return command === 'record_dislike_outcome' ? { ...result as object, released: [back] } : result
    }
    player.playAll(tracks('a', 'b', 'c'))
    await settled()
    await player.next()
    await settled()
    const { useToastStore } = await import('@/stores/toast')
    const { default: i18n } = await import('@/i18n')
    expect(playing()).toBe('b')
    expect(useToastStore().messages.map(({ text }) => text))
      .toEqual([i18n.global.t('player.heartbeat_dislike_song_released', { artist: 'artist', count: 2, song: 'b' })])
  })

  it('are still skipped when counting the skip fails', async () => {
    await dislike(counted('b', 2))
    host.invoke = async (command, args) => {
      if (command === 'record_dislike_outcome') throw new Error('database is locked')
      return engine.invoke(command, args)
    }
    player.playAll(tracks('a', 'b', 'c'))
    await endOfSong()
    expect([playing(), player.isPlaying]).toEqual(['c', true])
    const { useToastStore } = await import('@/stores/toast')
    expect(useToastStore().messages).toEqual([])
  })

  it('come back by themselves once their days are over', async () => {
    await dislike(disliked('b', { permanent: false, blockUntilMs: Date.now() + 60_000 }))
    player.playAll(tracks('a', 'b', 'c'))
    await settled()
    expect(player.upcomingTrack()?.title).toBe('c')
    await vi.advanceTimersByTimeAsync(5_000)
    await player.pause()
    await vi.advanceTimersByTimeAsync(60_000)
    expect(player.upcomingTrack()?.title).toBe('b')
  })

  it('are left alone in a queue shared with others', async () => {
    const { useListenTogetherStore } = await import('@/stores/listenTogether')
    await dislike(disliked('b'))
    player.playAll(tracks('a', 'b', 'c'))
    await settled()
    expect(player.queueSkips()(1)).toBe(true)
    useListenTogetherStore().roomId = 'room'
    expect(player.queueSkips()(1)).toBe(false)
  })
})

describe('a sleep timer inside a LAN room', () => {
  let suspended: number

  /** 房间接管后，安全暂停只停本机，切歌由主控决定 */
  async function enterLanRoom() {
    suspended = 0
    const { setLanTakeover } = await import('@/stores/player/lanTakeover')
    setLanTakeover({ suspend: () => { suspended++ }, persistedSession: () => null } as Parameters<typeof setLanTakeover>[0])
  }

  beforeEach(async () => {
    await player.playAll([localTrack('a'), localTrack('b')])
    await vi.advanceTimersByTimeAsync(1_000)
    await enterLanRoom()
  })

  it('stops this device when the song it waits for is over', async () => {
    player.startSleepTimerEndOfTrack()
    await player.stopLanAtTrackEnd(false)
    expect(suspended).toBe(1)
    expect(player.sleepTimerMode).toBeNull()
  })

  it('waits for the last song of the room when it was set to the end of the queue', async () => {
    player.startSleepTimerEndOfQueue()
    await player.stopLanAtTrackEnd(false)
    expect(suspended).toBe(0)
    expect(player.sleepTimerMode).toBe('end_of_queue')
    await player.stopLanAtTrackEnd(true)
    expect(suspended).toBe(1)
    expect(player.sleepTimerMode).toBeNull()
  })

  it('leaves a running countdown alone', async () => {
    player.startSleepTimer(30)
    await player.stopLanAtTrackEnd(true)
    expect(suspended).toBe(0)
    expect(player.sleepTimerMode).toBe('countdown')
  })

  it('also stops when this device reaches the end itself, and never picks the next song', async () => {
    player.startSleepTimerEndOfTrack()
    await vi.advanceTimersByTimeAsync(TRACK_MS + 2_000)
    expect(suspended).toBe(1)
    expect(player.sleepTimerMode).toBeNull()
    expect(engine.loads).toEqual([file('a')])
  })
})
