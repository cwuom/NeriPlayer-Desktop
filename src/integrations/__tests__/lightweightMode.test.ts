import { effectScope, nextTick, reactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useLightweightMode } from '@/integrations/lightweightMode'

const invoke = vi.fn()
const settings = reactive({
  closeToTray: true,
  lightweightMode: true,
  globalShortcutsEnabled: false,
  persistNow: vi.fn(),
})
const player = reactive({
  isLoadingAudio: false,
  sleepTimerMode: null,
  heartbeatSearching: false,
  playbackGenerationFloor: () => 7,
  trayPlaybackState: () => ({ generation: 7 }),
  flushForTray: vi.fn(),
})
const downloads = reactive({ runningDownloadCount: 0 })
const stats = {
  flushFinal: vi.fn(),
  msUntilPlayCount: () => null,
  traySession: () => null,
}

vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invoke(...args) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ warn: vi.fn() }) }))
vi.mock('@/modules/persistence/userData', () => ({ preloadedUserData: () => null }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => settings }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
vi.mock('@/stores/playbackStats', () => ({ usePlaybackStatsStore: () => stats }))
vi.mock('@/stores/download', () => ({ useDownloadStore: () => downloads }))
vi.mock('@/stores/lan', () => ({ useLanStore: () => ({ active: false, starting: false }) }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => ({ roomId: null }) }))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => ({ loggingIn: null }) }))
vi.mock('@/stores/sync', () => ({ useSyncStore: () => ({ isSyncing: false }) }))
vi.mock('@/stores/update', () => ({ useUpdateStore: () => ({ busy: false }) }))

describe('lightweight tray mode', () => {
  let scope: ReturnType<typeof effectScope>
  let mode: ReturnType<typeof useLightweightMode>

  beforeEach(() => {
    vi.useFakeTimers()
    vi.clearAllMocks()
    settings.closeToTray = true
    settings.lightweightMode = true
    settings.persistNow.mockResolvedValue(true)
    player.flushForTray.mockResolvedValue({ queue: null })
    downloads.runningDownloadCount = 0
    scope = effectScope()
    mode = scope.run(() => useLightweightMode(() => ({ route: '/library', nowPlaying: false })))!
  })

  afterEach(() => {
    scope.stop()
    vi.useRealTimers()
  })

  async function settle() {
    await nextTick()
    await vi.advanceTimersByTimeAsync(1500)
  }

  it('requires an explicit close with both tray settings enabled', async () => {
    settings.closeToTray = false
    mode.enterTray()
    await settle()
    settings.closeToTray = true
    settings.lightweightMode = false
    mode.enterTray()
    settings.lightweightMode = true
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    mode.enterTray()
    await settle()
    expect(invoke).toHaveBeenCalledWith('release_main_window', expect.objectContaining({
      snapshot: expect.objectContaining({ route: '/library', playback: { generation: 7 } }),
    }))
  })

  it('defers release until downloads and playback preparation finish', async () => {
    downloads.runningDownloadCount = 1
    mode.enterTray()
    await settle()
    player.isLoadingAudio = true
    downloads.runningDownloadCount = 0
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    player.isLoadingAudio = false
    await settle()
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('cancels a pending release when reopened during the flush', async () => {
    let finishSave!: (saved: boolean) => void
    settings.persistNow.mockReturnValueOnce(new Promise(resolve => { finishSave = resolve }))
    mode.enterTray()
    await settle()
    expect(stats.flushFinal).toHaveBeenCalledOnce()
    mode.cancelRelease()
    await nextTick()
    finishSave(true)
    await settle()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('keeps the original page if the settings or queue could not be saved', async () => {
    settings.persistNow.mockResolvedValueOnce(false)
    mode.enterTray()
    await settle()
    mode.cancelRelease()
    await nextTick()
    player.flushForTray.mockResolvedValueOnce(null)
    mode.enterTray()
    await settle()
    expect(invoke).not.toHaveBeenCalled()
  })
})
