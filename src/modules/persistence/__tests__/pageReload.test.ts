import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrayWindowSnapshot } from '@/modules/playback/playerState'
import { adoptPageReload, savePageReload } from '@/modules/persistence/pageReload'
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

function engine(overrides: Record<string, unknown> = {}) {
  return { is_playing: true, position_ms: 42_900, duration_ms: 200_000, loaded_generation: 7, ended: false, ...overrides }
}

describe('page reload hand-off', () => {
  let storage: ReturnType<typeof memoryStorage>

  async function restored() {
    userData.current = {}
    await adoptPageReload(storage)
    return userData.current.trayRestore
  }

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['Date'], now: NOW })
    storage = memoryStorage()
    invoke.mockReset()
  })

  afterEach(() => vi.useRealTimers())

  it('restores the saved session with the engine state, once', async () => {
    invoke.mockResolvedValue(engine())
    savePageReload(snapshot, storage)

    expect(await restored()).toEqual({
      snapshot, loadedGeneration: 7, positionMs: 42_900, durationMs: 200_000,
      isPlaying: true, ended: false, elapsedMs: 900, hidden: false, pageReload: true,
    })
    expect(invoke).toHaveBeenCalledWith('get_player_state')
    expect(await restored()).toBeUndefined()
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('counts no listening while the engine is paused', async () => {
    invoke.mockResolvedValue(engine({ is_playing: false }))
    savePageReload(snapshot, storage)
    expect(await restored()).toMatchObject({ isPlaying: false, elapsedMs: 0 })
  })

  it('does nothing on a normal start', async () => {
    expect(await restored()).toBeUndefined()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('prefers the session kept by the native tray and still drops its own', async () => {
    invoke.mockResolvedValue(engine())
    savePageReload(snapshot, storage)
    const fromTray = { hidden: true } as UserDataSnapshot['trayRestore']
    userData.current = { trayRestore: fromTray }
    await adoptPageReload(storage)
    expect(userData.current.trayRestore).toBe(fromTray)
    expect(storage.values.size).toBe(0)
  })

  it.each(['{broken', 'null', '{}'])('drops an unusable record: %s', async (raw) => {
    storage.setItem(KEY, raw)
    expect(await restored()).toBeUndefined()
    expect(storage.values.size).toBe(0)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('never blocks leaving or opening the page', async () => {
    const full = { ...storage, setItem: () => { throw new Error('quota') } }
    expect(() => savePageReload(snapshot, full)).not.toThrow()

    invoke.mockRejectedValue(new Error('engine gone'))
    savePageReload(snapshot, storage)
    expect(await restored()).toBeUndefined()

    userData.current = null
    invoke.mockResolvedValue(engine())
    savePageReload(snapshot, storage)
    await expect(adoptPageReload(storage)).resolves.toBeUndefined()
  })
})
