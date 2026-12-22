// @vitest-environment happy-dom
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'

interface SentEvent { type: string; state?: string; shouldPlay?: boolean; track?: { stableKey: string } }

const host = vi.hoisted(() => ({
  sent: [] as unknown[],
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: async (command: string, args: { event?: unknown }) => {
    if (command === 'lt_create_room') {
      return { ok: true, roomId: 'ABC234', role: 'controller', token: 'token', wsUrl: 'wss://room.test/ws' }
    }
    if (command === 'lt_connect_ws') host.listeners.get('lt:connected')?.({ payload: { connectionId: 'live' } })
    if (command === 'lt_send_event') { host.sent.push(args.event); return true }
    return null
  },
  isTauri: () => true,
  convertFileSrc: (path: string) => path,
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: async () => {},
  listen: async (name: string, callback: (event: { payload: unknown }) => void) => {
    host.listeners.set(name, callback)
    return () => {}
  },
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

const song = (id: number): TrackInfo => ({
  id: `netease:${id}`, title: `${id}`, artist: 'artist', album: '', durationMs: 60_000, coverUrl: '',
  audioUrl: '', source: 'netease',
})

// 暂停中换过音质后，继续播放要重新装载，可能失败或自动换到下一首：只能把房主的实际情况告诉房间
describe('a member asks the paused controller to play', () => {
  let room: ReturnType<typeof import('@/stores/listenTogether').useListenTogetherStore>
  let player: ReturnType<typeof import('@/stores/player').usePlayerStore>
  let sequence = 0

  beforeEach(async () => {
    const values = new Map<string, string>()
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => { values.set(key, value) },
      removeItem: (key: string) => { values.delete(key) },
    })
    host.sent = []
    host.listeners.clear()
    setActivePinia(createPinia())
    // i18n 在模块加载时就读 localStorage，要等上面的替身就位
    player = (await import('@/stores/player')).usePlayerStore()
    room = (await import('@/stores/listenTogether')).useListenTogetherStore()
    room.nickname = 'tester'
    player.queue = [song(1), song(2)]
    player.queueIndex = 0
    player.currentTrack = player.queue[0]
    await room.createRoom()
  }, 60_000)

  afterEach(async () => {
    await room.leaveRoom()
    vi.unstubAllGlobals()
  })

  /** 送达成员的继续请求，返回房主随后发给房间的事件 */
  async function requestPlay(resume: () => void) {
    const resumed = vi.fn(async () => resume())
    player.resume = resumed
    host.sent = []
    host.listeners.get('lt:message')?.({ payload: {
      type: 'member_control_requested', connectionId: 'live', track: { stableKey: 'netease:1' },
      causedBy: { userUuid: 'listener', type: 'REQUEST_PLAY', eventId: `member-${sequence++}` },
    } })
    await new Promise(resolve => setTimeout(resolve, 20))
    const events = (host.sent as SentEvent[]).map(event => [event.type, event.track?.stableKey, event.state ?? event.shouldPlay])
    return { resumed, events }
  }

  it.each<[string, () => void, unknown[]]>([
    ['plays', () => { player.isPlaying = true }, ['PLAY', 'netease:1', 'playing']],
    ['fails to load', () => {}, ['HEARTBEAT', 'netease:1', 'paused']],
    ['moves on to the next song', () => {
      Object.assign(player, { currentTrack: player.queue[1], queueIndex: 1, isPlaying: true })
    }, ['SET_TRACK', 'netease:2', true]],
  ])('reports what really happened when the controller %s', async (_, resume, expected) => {
    expect((await requestPlay(resume)).events).toEqual([expected])
  })

  it('announces nothing while a load the controller started is still running', async () => {
    player.isLoadingAudio = true
    const { resumed, events } = await requestPlay(() => {})
    expect(resumed).not.toHaveBeenCalled()
    expect(events).toEqual([])
  })
})
