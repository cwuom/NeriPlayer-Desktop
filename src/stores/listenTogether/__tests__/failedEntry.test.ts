// @vitest-environment happy-dom
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const host = vi.hoisted(() => ({
  commands: [] as string[],
  joinOk: true,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: async (command: string) => {
    host.commands.push(command)
    if (command === 'lt_create_room' || command === 'lt_join_room') {
      return host.joinOk
        ? { ok: true, roomId: 'ABC234', role: 'listener', token: 'token', wsUrl: 'wss://room.test/ws' }
        : { ok: false, error: 'room is full' }
    }
    if (command === 'lt_connect_ws') throw new Error('socket refused')
    return null
  },
  isTauri: () => true,
  convertFileSrc: (path: string) => path,
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: async () => {}, listen: async () => () => {} }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

describe('entering a room whose live connection fails', () => {
  let room: ReturnType<typeof import('@/stores/listenTogether').useListenTogetherStore>

  beforeEach(async () => {
    const values = new Map<string, string>()
    vi.stubGlobal('localStorage', {
      getItem: (key: string) => values.get(key) ?? null,
      setItem: (key: string, value: string) => { values.set(key, value) },
      removeItem: (key: string) => { values.delete(key) },
    })
    host.commands = []
    host.joinOk = true
    setActivePinia(createPinia())
    // i18n 在模块加载时就读 localStorage，要等上面的替身就位
    room = (await import('@/stores/listenTogether')).useListenTogetherStore()
    room.nickname = 'tester'
  })

  afterEach(() => { vi.unstubAllGlobals() })

  it.each(['join', 'create'] as const)('leaves the room completely (%s)', async (entry) => {
    if (entry === 'join') {
      await room.joinRoom('ABC234', 'secret')
    } else {
      const track = {
        id: 'netease:1', title: 'a', artist: 'artist', album: '', durationMs: 1_000, coverUrl: '',
        audioUrl: '', source: 'netease' as const,
      }
      const { usePlayerStore } = await import('@/stores/player')
      usePlayerStore().$patch({ currentTrack: track, queue: [track], queueIndex: 0 })
      await room.createRoom()
    }

    expect(host.commands).toContain('lt_connect_ws')
    expect(host.commands).toContain('lt_leave_room')
    expect(room.roomId).toBeNull()
    expect(room.connectionState).toBe('disconnected')
    expect(room.sessionError).toBe('socket refused')
  })

  it('does not send a leave request when the server refused the entry', async () => {
    host.joinOk = false
    await room.joinRoom('ABC234', 'secret')

    expect(host.commands).not.toContain('lt_leave_room')
    expect(room.connectionState).toBe('disconnected')
    expect(room.sessionError).toBe('room is full')
  })
})
