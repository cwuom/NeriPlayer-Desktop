import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { computed, nextTick, reactive, toRefs } from 'vue'
import { roamingModeById } from '@/modules/netease/roamingModes'
import { ROAMING_HANDOFF_TIMEOUT_MS } from '@/modules/netease/roamingStation'
import type { TrackInfo } from '@/types/track'
import { flushPromises } from './storeTestUtils'

const mocks = vi.hoisted(() => ({
  invoke: null as null | ((command: string, args?: Record<string, unknown>) => Promise<unknown>),
  toasts: [] as string[],
  auth: null as unknown as { netease: { loggedIn: boolean }; statusConfirmed: boolean },
  player: null as unknown as ReturnType<typeof createPlayer>,
  restore: null as null | { modeId: string; songIds: string[] },
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.invoke!(command, args),
}))
vi.mock('@/i18n', () => ({
  default: { global: { t: (key: string, params?: { error?: string }) => (params?.error ? `${key}:${params.error}` : key) } },
}))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/stores/auth', () => ({ AUTH_CHANGED_EVENT: 'neri:auth-changed', useAuthStore: () => mocks.auth }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: (text: string) => mocks.toasts.push(text) }) }))
vi.mock('@/modules/persistence/userData', () => ({
  preloadedUserData: () => ({ trayRestore: { snapshot: { playback: { roaming: mocks.restore } } } }),
}))

const { useRoamingStore } = await import('@/stores/roaming')

const track = (id: string) => ({ id }) as TrackInfo

function createPlayer() {
  const state = reactive({ queue: [] as TrackInfo[], queueEpoch: 0, currentTrack: null as TrackInfo | null, heartbeatEnabled: false })
  return reactive({
    ...toRefs(state),
    queueDisplayIndices: computed(() => state.queue.map((_, index) => index)),
    queueDisplayCurrentIndex: computed(() => state.queue.findIndex(item => item.id === state.currentTrack?.id)),
    playAll(songs: TrackInfo[]) {
      state.queue = [...songs]
      state.queueEpoch++
      state.currentTrack = songs[0]
      return true
    },
    addToQueueEnd: (song: TrackInfo) => { state.queue.push(song) },
    restoreQueue(...ids: string[]) {
      state.queue = ids.map(track)
      state.currentTrack = state.queue[0]
    },
    setHeartbeatEnabled: vi.fn((enabled: boolean) => { state.heartbeatEnabled = enabled }),
  })
}

let nextId: number
let events: EventTarget

const queueIds = () => mocks.player.queue.map(item => item.id)

function accountChanged(platform = 'netease') {
  events.dispatchEvent(new CustomEvent('neri:auth-changed', { detail: { platform, accountChanged: true } }))
}

beforeEach(() => {
  setActivePinia(createPinia())
  events = new EventTarget()
  vi.stubGlobal('window', events)
  nextId = 1
  mocks.toasts = []
  mocks.auth = reactive({ netease: { loggedIn: true }, statusConfirmed: true })
  mocks.player = createPlayer()
  mocks.restore = null
  mocks.invoke = vi.fn(async () => ({
    code: 200,
    data: Array.from({ length: 3 }, () => ({ id: nextId++, name: 'song', artists: [{ name: 'A' }], album: { name: 'B' }, duration: 1000 })),
  }))
})

describe('roaming store', () => {
  it('asks for the scene, plays it and turns heartbeat mode off', async () => {
    mocks.player.heartbeatEnabled = true
    const store = useRoamingStore()
    store.start(roamingModeById('NIGHT_EMO')!)
    expect(store.starting).toBe(true)
    expect(store.activeTitle).toBe('roaming.modes.NIGHT_EMO')
    await flushPromises()

    expect(mocks.invoke).toHaveBeenCalledWith('get_netease_roaming_songs', { mode: 'SCENE_RCMD', subMode: 'NIGHT_EMO' })
    expect(queueIds()).toEqual([1, 2, 3, 4, 5, 6].map(id => `netease:${id}`))
    expect(mocks.player.setHeartbeatEnabled).toHaveBeenCalledWith(false, { restoreQueue: false })
    expect(store.starting).toBe(false)
  })

  it('refills as playback moves on and ends when another list is played', async () => {
    const store = useRoamingStore()
    store.start(roamingModeById('DEFAULT')!)
    await flushPromises()
    mocks.player.currentTrack = mocks.player.queue[3]
    await flushPromises()
    expect(mocks.player.queue).toHaveLength(9)

    mocks.player.playAll([track('local:x')])
    await flushPromises()
    expect(store.activeMode).toBeNull()
    expect(queueIds()).toEqual(['local:x'])
  })

  it.each([['starting', false], ['playing', true]])('ends when heartbeat mode is turned on while %s', async (_stage, started) => {
    const store = useRoamingStore()
    store.start(roamingModeById('DEFAULT')!)
    if (started) await flushPromises()
    mocks.player.heartbeatEnabled = true
    await flushPromises()
    expect(store.activeMode).toBeNull()
    expect(mocks.player.queue).toHaveLength(started ? 6 : 0)
    expect(mocks.player.heartbeatEnabled).toBe(true)
  })

  it.each([
    ['takes over', false, 'DEFAULT'],
    ['stays off once heartbeat mode is on', true, undefined],
  ])('%s when the room plays its songs after the time limit', async (_name, heartbeat, expected) => {
    vi.useFakeTimers()
    try {
      const playAll = mocks.player.playAll
      let sent: TrackInfo[] = []
      mocks.player.playAll = songs => { sent = songs; return true }
      const store = useRoamingStore()
      store.start(roamingModeById('DEFAULT')!)
      await vi.advanceTimersByTimeAsync(ROAMING_HANDOFF_TIMEOUT_MS)
      expect(store.activeMode).toBeNull()
      expect(mocks.toasts).toEqual(['roaming.failed_not_played'])

      mocks.player.heartbeatEnabled = heartbeat
      await vi.advanceTimersByTimeAsync(0)
      playAll(sent)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.activeMode?.id).toBe(expected)
    } finally {
      vi.useRealTimers()
    }
  })

  it('ends when the NetEase account changes but not for other platforms', async () => {
    const store = useRoamingStore()
    store.start(roamingModeById('DEFAULT')!)
    await flushPromises()
    accountChanged('bilibili')
    await nextTick()
    expect(store.activeMode?.id).toBe('DEFAULT')
    accountChanged()
    await nextTick()
    expect(store.activeMode).toBeNull()
  })

  it('asks for a login instead of requesting songs', () => {
    mocks.auth.netease.loggedIn = false
    const store = useRoamingStore()
    store.start(roamingModeById('DEFAULT')!)
    expect(mocks.toasts).toEqual(['roaming.failed_login'])
    expect(mocks.invoke).not.toHaveBeenCalled()
  })

  it.each([
    ['API error: NETEASE_API code=301', 'roaming.failed_login'],
    ['API error: NETEASE_THROTTLED code=405', 'roaming.failed_generic:explore.netease_throttled'],
    ['Network error: offline', 'roaming.failed_generic:Network error: offline'],
  ])('explains a failed start: %s', async (error, text) => {
    mocks.invoke = async () => { throw error }
    useRoamingStore().start(roamingModeById('DEFAULT')!)
    await flushPromises()
    expect(mocks.toasts).toEqual([text])
  })

  it('takes the station back after the page was rebuilt, once the login state is known', async () => {
    mocks.restore = { modeId: 'RELAX', songIds: ['netease:101', 'netease:102'] }
    mocks.auth.statusConfirmed = false
    // 释放前用户往队列里手动加过几首别的歌，队列还归漫游
    mocks.player.restoreQueue('netease:101', 'netease:102', 'local:x', 'local:y', 'local:z')
    const store = useRoamingStore()
    expect(store.activeMode).toBeNull()
    // 登录状态还没确认（或者查询失败）又被释放：场景原样再交出去
    expect(store.session()).toEqual(mocks.restore)

    mocks.auth.statusConfirmed = true
    mocks.player.currentTrack = mocks.player.queue[4]
    await flushPromises()
    expect(store.activeMode?.id).toBe('RELAX')
    expect(mocks.player.queue.length).toBeGreaterThan(5)
  })

  it.each([
    ['another list was played', () => mocks.player.playAll([track('netease:101'), track('local:x')])],
    ['heartbeat mode was turned on', () => { mocks.player.heartbeatEnabled = true }],
    ['the account changed', () => accountChanged()],
  ])('does not take the station back when %s before the login state is known', async (_reason, meanwhile) => {
    mocks.restore = { modeId: 'RELAX', songIds: ['netease:101'] }
    mocks.auth.statusConfirmed = false
    mocks.player.restoreQueue('netease:101')
    const store = useRoamingStore()
    meanwhile()
    expect(store.session()).toBeNull()
    mocks.auth.statusConfirmed = true
    await flushPromises()
    expect(store.activeMode).toBeNull()
    expect(mocks.invoke).not.toHaveBeenCalled()
  })

  it('drops the saved scene when signed out', async () => {
    mocks.restore = { modeId: 'RELAX', songIds: ['netease:101'] }
    mocks.auth.netease.loggedIn = false
    mocks.player.restoreQueue('netease:101')
    const store = useRoamingStore()
    await flushPromises()
    expect(store.activeMode).toBeNull()
    expect(store.session()).toBeNull()
  })
})
