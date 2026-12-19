import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrayWindowSnapshot } from '@/modules/playback/playerState'
import { adoptPageReload, finishPageReload, savePageReload, type PageReloadSession } from '@/modules/persistence/pageReload'
import type { UserDataSnapshot } from '@/modules/persistence/userData'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
const userData = vi.hoisted(() => ({ current: null as Partial<UserDataSnapshot> | null }))
vi.mock('@/modules/persistence/userData', () => ({ preloadedUserData: () => userData.current }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ warn: vi.fn() }) }))

const KEY = 'neri:page-reload'
const NOW = 1_765_000_000_000

function memoryStorage() {
  const values = new Map<string, string>()
  return {
    values,
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
    removeItem: (key: string) => { values.delete(key) },
  }
}

const snapshot = {
  route: '/stats', nowPlaying: false, playback: { generation: 7, trackKey: '[null,"a"]', positionMs: 42_000 },
  msUntilPlayCount: 18_000, statsSettledAtMs: NOW - 900,
} as unknown as TrayWindowSnapshot
const pendingStats = [{ receipt: 'r-1', track: {}, listenedMs: 900, playCountIncrement: 1, localPlaylistId: null }]
const session: PageReloadSession = { snapshot, playbackState: { queue: null, queueIndex: 1 }, pendingStats }

function engine(overrides: Record<string, unknown> = {}) {
  return { is_playing: true, position_ms: 42_900, duration_ms: 200_000, loaded_generation: 7, ended: false, speed: 1, ...overrides }
}

describe('page reload hand-off', () => {
  let storage: ReturnType<typeof memoryStorage>

  async function restored() {
    userData.current = { playbackState: { queue: ['saved'], queueIndex: 0, volume: 1 } }
    await adoptPageReload(storage)
    return userData.current.trayRestore
  }

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'], now: NOW })
    storage = memoryStorage()
    invoke.mockReset()
  })

  afterEach(() => vi.useRealTimers())

  it('restores the saved session with the engine state until a page has taken it over', async () => {
    invoke.mockResolvedValue(engine())
    savePageReload(session, storage)

    expect(await restored()).toEqual({
      snapshot, loadedGeneration: 7, positionMs: 42_900, durationMs: 200_000,
      isPlaying: true, ended: false, elapsedMs: 900, hidden: false, pageReload: { pendingStats },
    })
    expect(invoke).toHaveBeenCalledWith('get_player_state')

    // 还没挂载就又被刷新：下一个页面照样接得回
    expect(await restored()).toMatchObject({ snapshot, loadedGeneration: 7, pageReload: { pendingStats } })
    finishPageReload(storage)
    expect(await restored()).toBeUndefined()
    expect(invoke).toHaveBeenCalledTimes(2)
  })

  it.each([
    ['paused before the reload', { is_playing: false, position_ms: 42_000 }, 0],
    ['stopped during the reload', { is_playing: false, position_ms: 42_300 }, 300],
    ['finished during the reload', { is_playing: false, ended: true, position_ms: 42_500 }, 500],
    ['playing at double speed', { speed: 2, position_ms: 43_400 }, 700],
    ['reporting a position ahead of the clock', { position_ms: 60_000 }, 900],
  ])('counts only what was heard: %s', async (_name, state, elapsedMs) => {
    invoke.mockResolvedValue(engine(state))
    savePageReload(session, storage)
    expect(await restored()).toMatchObject({ elapsedMs })
  })

  it('takes over the playback state, reusing the saved queue only when it is confirmed', async () => {
    invoke.mockResolvedValue(engine())
    savePageReload(session, storage)
    await restored()
    expect(userData.current?.playbackState).toEqual({ queue: ['saved'], queueIndex: 1 })

    savePageReload({ ...session, playbackState: { queue: ['edited', 'saved'], queueIndex: 1 } }, storage)
    await restored()
    expect(userData.current?.playbackState).toEqual({ queue: ['edited', 'saved'], queueIndex: 1 })
  })

  it('keeps enough to stop the old playback when the engine does not answer', async () => {
    invoke.mockRejectedValue(new Error('engine gone'))
    savePageReload(session, storage)
    expect(await restored()).toMatchObject({ snapshot, loadedGeneration: null, isPlaying: false, pageReload: { pendingStats } })
  })

  it('only stops the old playback when the unsaved queue does not fit', async () => {
    invoke.mockResolvedValue(engine())
    const setItem = (key: string, value: string) => {
      if (value.includes('huge')) throw new Error('quota')
      storage.setItem(key, value)
    }
    savePageReload({ ...session, playbackState: { queue: ['huge'] } }, { ...storage, setItem })
    expect(await restored()).toMatchObject({ snapshot: { playback: { generation: null, positionMs: 42_000 } }, pageReload: { pendingStats } })
    expect(userData.current?.playbackState).toMatchObject({ queue: ['saved'] })
  })

  it('does nothing on a normal start', async () => {
    expect(await restored()).toBeUndefined()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('prefers the session kept by the native tray', async () => {
    invoke.mockResolvedValue(engine())
    savePageReload(session, storage)
    const fromTray = { hidden: true } as UserDataSnapshot['trayRestore']
    userData.current = { trayRestore: fromTray }
    await adoptPageReload(storage)
    expect(userData.current.trayRestore).toBe(fromTray)
  })

  it.each(['{broken', 'null', '{}'])('ignores an unusable record: %s', async (raw) => {
    storage.setItem(KEY, raw)
    expect(await restored()).toBeUndefined()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('never blocks leaving or opening the page', async () => {
    const full = { ...storage, setItem: () => { throw new Error('quota') } }
    expect(() => savePageReload(session, full)).not.toThrow()

    const blocked = { ...storage, getItem: () => { throw new Error('blocked') } }
    await expect(adoptPageReload(blocked)).resolves.toBeUndefined()
    expect(() => finishPageReload({ ...storage, removeItem: () => { throw new Error('blocked') } })).not.toThrow()

    userData.current = null
    invoke.mockResolvedValue(engine())
    savePageReload(session, storage)
    await expect(adoptPageReload(storage)).resolves.toBeUndefined()
  })
})
