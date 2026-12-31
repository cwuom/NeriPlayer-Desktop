// @vitest-environment happy-dom
// 用真实的 player / playbackStats store 和一个活得比页面久的假引擎，复现 issue #155 的两个现象
import { createPinia, setActivePinia } from 'pinia'
import { effectScope, type EffectScope } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'

const TRACK_MS = 60_000
const LOAD_MS = 300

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

/** 原生进程：页面重新加载时它一直在 */
class Engine {
  current = 0
  loaded: number | null = null
  playing = false
  ended = false
  playbackState: Args | null = null
  sessions: Array<{ id: string; listenedMs: number; plays: number }> = []
  stateUnavailable = false
  private receipts = new Set<unknown>()
  private position = 0
  private since = 0
  private transition = 0

  positionMs() {
    return Math.min(TRACK_MS, this.position + (this.playing ? Date.now() - this.since : 0))
  }

  async invoke(command: string, args: Args = {}): Promise<unknown> {
    switch (command) {
      case 'begin_playback_request':
        if ((args.requestGeneration as number) < this.current) throw new Error('superseded')
        this.current = args.requestGeneration as number
        return null
      case 'play_file':
      case 'crossfade_file':
        return this.load(args.requestGeneration as number)
      case 'pause':
        this.position = this.positionMs()
        this.playing = false
        return null
      case 'abandon_previous_playback':
        await this.invoke('begin_playback_request', args)
        return this.invoke('pause')
      case 'get_player_state':
        if (this.stateUnavailable) throw new Error('unavailable')
        return {
          is_playing: this.playing, position_ms: this.positionMs(), duration_ms: TRACK_MS,
          loaded_generation: this.loaded === this.current ? this.loaded : null, ended: this.ended, speed: 1,
        }
      case 'record_playback_session': {
        const session = args.session as {
          track: { id: string }; listenedMs: number; playCountIncrement: number; receipt: string
        }
        if (this.receipts.has(session.receipt)) return null
        this.receipts.add(session.receipt)
        this.sessions.push({ id: session.track.id, listenedMs: session.listenedMs, plays: session.playCountIncrement })
        return null
      }
      case 'save_playback_state': {
        const state = args.state as Args
        this.playbackState = { ...state, queue: state.queue ?? this.playbackState?.queue }
        return null
      }
      case 'load_user_data_snapshot':
        return {
          playbackState: this.playbackState, history: { entries: [], deletions: [] }, lyricOffsets: {},
          biliVideoSkipRules: [], migrated: { playbackState: true, history: true, lyricOffsets: true, dislikedSongs: true },
        }
      default:
        return null
    }
  }

  private async load(generation: number) {
    await new Promise(resolve => setTimeout(resolve, LOAD_MS))
    if (generation !== this.current) throw new Error('superseded')
    Object.assign(this, { loaded: generation, playing: true, ended: false, position: 0, since: Date.now() })
    this.transition++
    return TRACK_MS
  }

  tick() {
    if (this.loaded === null) return
    if (this.playing && this.positionMs() >= TRACK_MS) Object.assign(this, { position: TRACK_MS, playing: false, ended: true })
    const payload = {
      positionMs: this.positionMs(), durationMs: TRACK_MS, requestGeneration: this.loaded,
      endedTransition: this.ended ? this.transition : null,
    }
    for (const handler of host.listeners.get('player:position') ?? []) handler({ payload })
  }

  heard(id: string) {
    const own = this.sessions.filter(session => session.id === id)
    return {
      listenedMs: own.reduce((total, session) => total + session.listenedMs, 0),
      plays: own.reduce((total, session) => total + session.plays, 0),
    }
  }
}

function memoryStorage() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
    removeItem: (key: string) => { values.delete(key) },
  }
}

function track(id: string): TrackInfo {
  return {
    id: `local:${id}`, title: id, artist: 'artist', album: '', durationMs: TRACK_MS, coverUrl: '',
    audioUrl: `/music/${id}.flac`, source: 'local',
  }
}

/** 离页时发出的写入：照常确认、送达但页面等不到确认、根本没送达 */
type UnloadWrites = 'confirmed' | 'unconfirmed' | 'lost'

interface ReloadOptions {
  writes?: UnloadWrites
  /** 离开到新页面开始启动之间的时间 */
  loadingMs?: number
  /** 新页面读到会话、还没挂载就又被刷新 */
  interrupted?: boolean
}

interface Page {
  player: ReturnType<typeof import('@/stores/player').usePlayerStore>
  stats: ReturnType<typeof import('@/stores/playbackStats').usePlaybackStatsStore>
  joinOnlineRoom: () => Promise<void>
  reload: (options?: ReloadOptions) => Promise<Page>
}

describe('listening statistics and reloads with the real stores', () => {
  let engine: Engine
  let scope: EffectScope | undefined
  let ticker: ReturnType<typeof setInterval>

  /** 与 main.ts、App.vue 相同的启动顺序 */
  async function openPage(crossfade: boolean, interrupted = false): Promise<Page> {
    vi.resetModules()
    host.listeners.clear()
    const { preloadUserData, preloadedUserData } = await import('@/modules/persistence/userData')
    const { adoptPageReload, finishPageReload, savePageReload } = await import('@/modules/persistence/pageReload')
    const { useSettingsStore } = await import('@/stores/settings')
    const { usePlayerStore } = await import('@/stores/player')
    const { usePlaybackStatsStore } = await import('@/stores/playbackStats')
    const { useLightweightMode } = await import('@/integrations/lightweightMode')
    if (await preloadUserData()) await adoptPageReload()
    if (interrupted) return openPage(crossfade)
    setActivePinia(createPinia())
    useSettingsStore().crossfadeNext = crossfade
    const player = usePlayerStore()
    const stats = usePlaybackStatsStore()
    scope = effectScope()
    const mode = scope.run(() => useLightweightMode({
      view: () => ({ route: '/', nowPlaying: false }), playHistoryListenedMs: () => null, playHistoryStartedAtMs: () => null,
      syncDeadlines: () => ({}), playHistoryNeedsPage: () => false,
    }))!
    stats.attach(preloadedUserData()?.trayRestore)
    finishPageReload()
    player.initEvents()
    await vi.advanceTimersByTimeAsync(0)

    return {
      player,
      stats,
      async joinOnlineRoom() {
        const { useListenTogetherStore } = await import('@/stores/listenTogether')
        useListenTogetherStore().roomId = 'room'
      },
      async reload({ writes = 'confirmed', loadingMs = 0, interrupted = false }: ReloadOptions = {}) {
        if (writes !== 'confirmed') {
          host.invoke = (command, args) => {
            if (writes === 'unconfirmed') void engine.invoke(command, args)
            return new Promise(() => {})
          }
        }
        void player.flushPlayerState()
        void stats.flushFinal()
        const session = mode.reloadSession()
        if (session) savePageReload(session)
        await vi.advanceTimersByTimeAsync(0)
        stats.detach()
        scope?.stop()
        host.listeners.clear()
        host.invoke = (command, args) => engine.invoke(command, args)
        await vi.advanceTimersByTimeAsync(loadingMs)
        return openPage(crossfade, interrupted)
      },
    }
  }

  beforeEach(() => {
    vi.useFakeTimers()
    // 不依赖运行时自带的 Web Storage：新版 Node 的 localStorage 会盖住 happy-dom 的
    vi.stubGlobal('sessionStorage', memoryStorage())
    vi.stubGlobal('localStorage', memoryStorage())
    engine = new Engine()
    host.invoke = (command, args) => engine.invoke(command, args)
    ticker = setInterval(() => engine.tick(), 250)
  })

  afterEach(() => {
    clearInterval(ticker)
    scope?.stop()
    vi.unstubAllGlobals()
    vi.useRealTimers()
  })

  it.each([false, true])('records the full length of every track played to its end (crossfade: %s)', async (crossfade) => {
    const { player } = await openPage(crossfade)
    await player.playAll([track('a'), track('b'), track('c')])
    await vi.advanceTimersByTimeAsync(2 * (TRACK_MS + LOAD_MS + 500) + 5_000)

    expect(player.currentTrack?.id).toBe('local:c')
    for (const id of ['local:a', 'local:b']) {
      const { listenedMs, plays } = engine.heard(id)
      expect(plays).toBe(1)
      expect(Math.abs(listenedMs - TRACK_MS)).toBeLessThan(1_000)
    }
  })

  it('still shows the track as playing after a reload and keeps its play counted once', async () => {
    const first = await openPage(false)
    await first.player.playAll([track('a'), track('b')])
    await vi.advanceTimersByTimeAsync(20_000)

    const { player } = await first.reload()
    expect(engine.playing).toBe(true)
    expect(player.isPlaying).toBe(true)
    expect(player.currentTrack?.id).toBe('local:a')
    expect(Math.abs(player.positionMs - engine.positionMs())).toBeLessThan(1_000)

    // 接回之后照常播完、切到下一首，同一次播放不会计两次
    await vi.advanceTimersByTimeAsync(TRACK_MS)
    expect(player.currentTrack?.id).toBe('local:b')
    const { listenedMs, plays } = engine.heard('local:a')
    expect(plays).toBe(1)
    expect(Math.abs(listenedMs - TRACK_MS)).toBeLessThan(1_000)
  })

  it.each(['unconfirmed', 'lost'] as const)(
    'counts the play once when the writes made while leaving are %s', async (writes) => {
      const first = await openPage(false)
      await first.player.playAll([track('a'), track('b')])
      // 30 秒的计次门槛落在两次定期结算之间，由离页那次结算跨过
      await vi.advanceTimersByTimeAsync(40_000)
      expect(engine.heard('local:a').plays).toBe(0)

      await first.reload({ writes })
      await vi.advanceTimersByTimeAsync(TRACK_MS)
      const { listenedMs, plays } = engine.heard('local:a')
      expect(plays).toBe(1)
      expect(Math.abs(listenedMs - TRACK_MS)).toBeLessThan(1_000)
    },
  )

  it('continues with the queue as it was left even if saving it never went out', async () => {
    const first = await openPage(false)
    await first.player.playAll([track('a'), track('b')])
    await vi.advanceTimersByTimeAsync(5_000)
    first.player.addToQueueNext(track('c'))

    const { player } = await first.reload({ writes: 'lost' })
    expect(player.queue.map(item => item.id)).toEqual(['local:a', 'local:c', 'local:b'])
    await vi.advanceTimersByTimeAsync(TRACK_MS)
    expect(player.currentTrack?.id).toBe('local:c')
    expect(engine.playing).toBe(true)
  })

  it('hands the session on when the page is reloaded again before it mounted', async () => {
    const first = await openPage(false)
    await first.player.playAll([track('a'), track('b')])
    await vi.advanceTimersByTimeAsync(40_000)

    const { player } = await first.reload({ writes: 'lost', interrupted: true })
    expect(player.isPlaying).toBe(true)
    await vi.advanceTimersByTimeAsync(TRACK_MS)
    expect(player.currentTrack?.id).toBe('local:b')
    const { listenedMs, plays } = engine.heard('local:a')
    expect(plays).toBe(1)
    expect(Math.abs(listenedMs - TRACK_MS)).toBeLessThan(1_000)
  })

  describe('when an edited queue is still being written as it is changed back', () => {
    const ids = (queue: unknown) => (queue as TrackInfo[]).map(item => item.id)
    let landed: Array<() => void>

    /** 已保存 [a, b]，[a, c, b] 正在写，界面上又改回 [a, b] */
    async function editAndRevert(confirmWrites: boolean) {
      const page = await openPage(false)
      await page.player.playAll([track('a'), track('b')])
      await vi.advanceTimersByTimeAsync(5_000)
      landed = []
      host.invoke = (command, args) => command !== 'save_playback_state'
        ? engine.invoke(command, args)
        : new Promise((resolve) => {
            landed.push(() => {
              const written = engine.invoke(command, args)
              if (confirmWrites) resolve(written)
            })
          })
      page.player.addToQueueNext(track('c'))
      await vi.advanceTimersByTimeAsync(500)
      expect(landed).toHaveLength(1)
      page.player.removeFromQueue(1)
      expect(ids(page.player.queue)).toEqual(['local:a', 'local:b'])
      return page
    }

    it('reopens with the queue on screen, not the one written last', async () => {
      const page = await editAndRevert(false)
      setTimeout(() => landed[0](), 100)
      const { player } = await page.reload({ writes: 'lost', loadingMs: 500 })
      expect(ids(engine.playbackState?.queue)).toEqual(['local:a', 'local:c', 'local:b'])
      expect(ids(player.queue)).toEqual(['local:a', 'local:b'])
    })

    it('ends up with the queue on screen in the database', async () => {
      await editAndRevert(true)
      await vi.advanceTimersByTimeAsync(500)
      landed[0]()
      await vi.advanceTimersByTimeAsync(0)
      landed[1]()
      await vi.advanceTimersByTimeAsync(0)
      expect(ids(engine.playbackState?.queue)).toEqual(['local:a', 'local:b'])
    })

    it('does not take an older write for the latest one', async () => {
      const { player } = await editAndRevert(true)
      await vi.advanceTimersByTimeAsync(500)
      // [a, c, b] 写完、[a, b] 还在写，这时又改成 [a, c, b]：它不在库里，要重新写一遍
      landed[0]()
      await vi.advanceTimersByTimeAsync(0)
      player.addToQueueNext(track('c'))
      await vi.advanceTimersByTimeAsync(500)
      landed[1]()
      await vi.advanceTimersByTimeAsync(0)
      landed[2]()
      await vi.advanceTimersByTimeAsync(0)
      expect(ids(engine.playbackState?.queue)).toEqual(['local:a', 'local:c', 'local:b'])
    })
  })

  it('keeps the listening up to the end of a track that finished while the page was loading', async () => {
    const first = await openPage(false)
    await first.player.playAll([track('a'), track('b')])
    await vi.advanceTimersByTimeAsync(TRACK_MS - 2_000)

    const { player } = await first.reload({ loadingMs: 8_000 })
    await vi.advanceTimersByTimeAsync(5_000)
    expect(player.currentTrack?.id).toBe('local:b')
    const { listenedMs, plays } = engine.heard('local:a')
    expect(plays).toBe(1)
    expect(Math.abs(listenedMs - TRACK_MS)).toBeLessThan(1_000)
  })

  it('stops instead of advancing on its own after reloading inside an online room', async () => {
    const first = await openPage(false)
    await first.player.playAll([track('a'), track('b')])
    await vi.advanceTimersByTimeAsync(20_000)
    await first.joinOnlineRoom()

    const { player } = await first.reload()
    expect(player.isPlaying).toBe(false)
    expect(engine.playing).toBe(false)
    await vi.advanceTimersByTimeAsync(2 * TRACK_MS)
    expect(player.currentTrack?.id).toBe('local:a')
  })

  it('stops the old playback when the engine cannot be asked about it', async () => {
    const first = await openPage(false)
    await first.player.playAll([track('a')])
    await vi.advanceTimersByTimeAsync(5_000)
    engine.stateUnavailable = true

    const { player } = await first.reload()
    expect(player.isPlaying).toBe(false)
    expect(engine.playing).toBe(false)
  })

  it('stays paused after reloading a paused track', async () => {
    const first = await openPage(false)
    await first.player.playAll([track('a')])
    await vi.advanceTimersByTimeAsync(5_000)
    await first.player.pause()

    const { player } = await first.reload()
    expect(player.isPlaying).toBe(false)
    expect(engine.playing).toBe(false)
  })

  it('does not leave sound behind a paused page when the reload interrupts loading', async () => {
    const first = await openPage(true)
    await first.player.playAll([track('a'), track('b')])
    await vi.advanceTimersByTimeAsync(5_000)
    void first.player.next()
    await vi.advanceTimersByTimeAsync(LOAD_MS / 2)

    const { player } = await first.reload()
    await vi.advanceTimersByTimeAsync(LOAD_MS * 2)
    expect(player.currentTrack?.id).toBe('local:b')
    expect(player.isPlaying).toBe(false)
    expect(engine.playing).toBe(false)
  })
})
