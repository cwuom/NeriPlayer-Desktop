// @vitest-environment happy-dom
// 听众一侧的真实 store：电脑校时、睡眠和断线以后，播放位置和连接要自己回到正轨
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

type Args = Record<string, unknown>

const host = vi.hoisted(() => ({
  invoke: (_command: string, _args: Args): unknown => null,
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: async (command: string, args: Args = {}) => host.invoke(command, args),
  isTauri: () => true,
  convertFileSrc: (path: string) => path,
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: async () => {},
  listen: async (name: string, callback: (event: { payload: unknown }) => void) => {
    host.listeners.set(name, callback)
    return () => { if (host.listeners.get(name) === callback) host.listeners.delete(name) }
  },
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

const NETWORK_MS = 50
const START_POSITION_MS = 10_000
/** 两端的时钟本来就差一点 */
const SERVER_FAST_MS = 1_000
const track = {
  stableKey: 'netease:1', channelId: 'netease', audioId: '1', name: 'song', artist: 'artist', durationMs: 3_600_000,
}

/** 房间服务器：有自己的时钟，一直在放同一首歌 */
class RoomServer {
  /** 服务器时间比本机单调时钟快多少；电脑睡眠时单调时钟停走，服务器不会停 */
  aheadMs = Date.now() - performance.now() + SERVER_FAST_MS
  startedAt = 0
  answersPings = true
  closed = false
  offline = false
  connections = 0
  joins = 0
  leaves = 0
  pings: number[] = []

  now() { return performance.now() + this.aheadMs }

  positionMs() { return START_POSITION_MS + this.now() - this.startedAt }

  private state() {
    return {
      roomId: 'ABC234', version: 1, schemaVersion: 2, settings: {}, members: [], queue: [track], currentIndex: 0, track,
      playback: {
        state: 'playing', basePositionMs: START_POSITION_MS, baseTimestampMs: this.startedAt, playbackRate: 1,
      },
      roomStatus: 'active', updatedAt: this.startedAt,
    }
  }

  send(payload: Args) {
    host.listeners.get('lt:message')?.({ payload: { connectionId: `c${this.connections}`, nowMs: this.now(), ...payload } })
  }

  drop(reason = 'connection reset') {
    host.listeners.get('lt:disconnected')?.({ payload: { connectionId: `c${this.connections}`, code: 1006, reason } })
  }

  invoke(command: string, args: Args): unknown {
    switch (command) {
      case 'lt_join_room':
        if (this.offline) throw new Error('network unreachable')
        this.joins++
        return this.closed
          ? { ok: false, error: 'room closed' }
          : { ok: true, roomId: 'ABC234', role: 'listener', wsUrl: 'wss://room.test/ws', state: this.state() }
      case 'lt_connect_ws':
        this.connections++
        host.listeners.get('lt:connected')?.({ payload: { connectionId: `c${this.connections}` } })
        this.send({ type: 'welcome', role: 'listener', state: this.state() })
        return null
      case 'lt_get_room_state':
        return { ok: true, state: this.state(), serverNowMs: this.now() }
      case 'lt_send_ping':
        this.pings.push(performance.now())
        if (this.answersPings) {
          setTimeout(() => {
            const nowMs = this.now()
            setTimeout(() => this.send({ type: 'np_pong', t: args.t, nowMs }), NETWORK_MS)
          }, NETWORK_MS)
        }
        return null
      case 'lt_leave_room':
        this.leaves++
        return null
      default:
        return null
    }
  }
}

describe('a listener in an online room', () => {
  let server: RoomServer
  let room: ReturnType<typeof import('@/stores/listenTogether').useListenTogetherStore>
  let player: ReturnType<typeof import('@/stores/player').usePlayerStore>
  let playback: ReturnType<typeof setInterval>
  let seeks: number[] = []
  let rate = 1

  const seconds = (count: number) => vi.advanceTimersByTimeAsync(count * 1_000)
  const drift = () => Math.abs(player.positionMs - server.positionMs())

  beforeEach(async () => {
    const values = new Map<string, string>()
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => { values.set(key, value) },
      removeItem: (key: string) => { values.delete(key) },
    })
    // i18n 在模块加载时就读 localStorage，要等上面的替身就位
    const { usePlayerStore } = await import('@/stores/player')
    const { useListenTogetherStore } = await import('@/stores/listenTogether')
    vi.useFakeTimers()
    host.listeners.clear()
    server = new RoomServer()
    server.startedAt = server.now()
    host.invoke = (command, args) => server.invoke(command, args)
    seeks = []
    rate = 1
    setActivePinia(createPinia())
    player = usePlayerStore()
    player.play = async (song, _source, positionMs) => {
      Object.assign(player, { currentTrack: song, positionMs: positionMs ?? 0, isPlaying: true, hasPlaybackSession: true })
    }
    player.seekTo = async (positionMs) => {
      seeks.push(positionMs)
      player.positionMs = positionMs
    }
    player.setListenTogetherSyncPlaybackRate = async (next) => { rate = next ?? 1 }
    playback = setInterval(() => { if (player.isPlaying) player.positionMs += 250 * rate }, 250)
    room = useListenTogetherStore()
    room.nickname = 'tester'
    await room.joinRoom('ABC234')
    await seconds(25)
  })

  afterEach(async () => {
    await room.leaveRoom()
    clearInterval(playback)
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  it('plays along with the room', () => {
    expect(room.isConnected).toBe(true)
    expect(seeks).toEqual([])
    expect(drift()).toBeLessThan(600)
  })

  it.each([60_000, -60_000])('does not jump when the system clock is corrected by %i ms', async (correction) => {
    const pings = server.pings.length
    vi.setSystemTime(Date.now() + correction)
    await seconds(8)
    expect(server.pings.length).toBe(pings + 1)
    await seconds(60)
    expect(seeks).toEqual([])
    expect(drift()).toBeLessThan(600)
    expect(server.connections).toBe(1)
  })

  it('catches up with the room after the computer was asleep', async () => {
    const asleepMs = 300_000
    vi.setSystemTime(Date.now() + asleepMs)
    server.aheadMs += asleepMs
    expect(drift()).toBeGreaterThan(asleepMs - 1_000)
    await seconds(17)
    expect(drift()).toBeLessThan(1_000)
    expect(seeks.length).toBeGreaterThan(0)
    expect(server.connections).toBe(1)
  })

  it('waits for the answer to a ping and replaces a connection that stays silent', async () => {
    server.answersPings = false
    const answered = server.pings.length
    await seconds(40)
    // 上一个还没有回音时不加发
    expect(server.pings.length).toBe(answered + 1)
    expect(server.connections).toBe(1)
    server.answersPings = true
    await seconds(30)
    expect(server.connections).toBe(2)
    expect(server.joins).toBe(2)
    expect(room.isConnected).toBe(true)
  })

  it('keeps a connection on which any message arrives', async () => {
    server.answersPings = false
    for (let minute = 0; minute < 3; minute++) {
      await seconds(30)
      server.send({ type: 'pong' })
      await seconds(30)
      server.send({ type: 'pong' })
    }
    expect(server.connections).toBe(1)
  })

  it('comes back to where the room is after the network was away', async () => {
    server.offline = true
    server.drop()
    expect(room.isConnected).toBe(false)
    player.isPlaying = false
    await seconds(60)
    expect(server.connections).toBe(1)
    server.offline = false
    await seconds(20)
    expect(room.isConnected).toBe(true)
    player.isPlaying = true
    await seconds(17)
    expect(drift()).toBeLessThan(1_000)
  })

  it('ends the session when the room was closed meanwhile', async () => {
    server.closed = true
    server.drop()
    await seconds(5)
    expect(room.roomId).toBeNull()
    expect(room.connectionState).toBe('disconnected')
  })

  it('ends the session after too many failed attempts', async () => {
    server.offline = true
    server.drop()
    await seconds(60)
    expect(room.roomId).toBe('ABC234')
    await seconds(200)
    expect(room.roomId).toBeNull()
    expect(room.connectionState).toBe('disconnected')
  })
})
