import { effectScope, nextTick, reactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useLightweightMode } from '@/integrations/lightweightMode'
import { runPageWork } from '@/modules/persistence/pageWork'

const invoke = vi.fn()
const settings = reactive({
  closeToTray: true,
  lightweightMode: true,
  globalShortcutsEnabled: false,
  rememberLongFormProgress: false,
  localLyricsApiEnabled: false,
  persistNow: vi.fn(),
})
const player = reactive({
  isPlaying: false,
  isLoadingAudio: false,
  sleepTimerMode: null,
  pageNeeded: false,
  currentTrack: { id: 'podcast', durationMs: 3_600_000 },
  needsPageForPlayback(): boolean { return this.pageNeeded },
  playbackGenerationFloor: () => 7,
  trayPlaybackState: () => ({ generation: 7 }),
  flushForTray: vi.fn(),
  stateForReload: () => ({ queue: null, queueIndex: 2 }),
})
const roaming = { modeId: 'RELAX', songIds: ['netease:1'] }
const playHistory = { listenedMs: null as number | null }
const downloads = reactive({ runningDownloadCount: 0 })
const stats = {
  handOffToTray: vi.fn(() => ({ saved: Promise.resolve(), msUntilPlayCount: 5_000, session: null })),
  resumeAfterTrayHandOff: vi.fn(),
  msUntilPlayCount: () => 12_000,
  unconfirmedSessions: () => [{ receipt: 'r-1' }],
}
const lan = reactive({ active: false, starting: false })
const listenTogether = reactive({ isInSession: false })
const playHistoryPage = reactive({ needed: false })
const currentLyrics = reactive({ pending: false, improving: false })
const biliParts = reactive({ collection: null as object | null })
const auth = reactive({ loggingIn: null, statusChecked: true })

const platform = vi.hoisted(() => ({ linux: false }))
vi.mock('@/modules/shortcuts/platform', async importOriginal => ({
  ...await importOriginal<typeof import('@/modules/shortcuts/platform')>(),
  get isLinuxPlatform() { return platform.linux },
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invoke(...args) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ warn: vi.fn() }) }))
vi.mock('@/modules/persistence/userData', () => ({ preloadedUserData: () => null }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => settings }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
vi.mock('@/stores/roaming', () => ({ useRoamingStore: () => ({ session: () => roaming }) }))
vi.mock('@/stores/playbackStats', () => ({ usePlaybackStatsStore: () => stats }))
vi.mock('@/stores/biliVideoParts', () => ({ useBiliVideoPartsStore: () => biliParts }))
vi.mock('@/stores/currentLyrics', () => ({ useCurrentLyricsStore: () => currentLyrics }))
vi.mock('@/stores/download', () => ({ useDownloadStore: () => downloads }))
vi.mock('@/stores/lan', () => ({ useLanStore: () => lan }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => listenTogether }))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => auth }))
vi.mock('@/stores/sync', () => ({ useSyncStore: () => ({ isSyncing: false }) }))
vi.mock('@/stores/update', () => ({ useUpdateStore: () => ({ busy: false, stagedForTray: () => ({ latestVersion: '2.0.0' }) }) }))

describe('lightweight tray mode', () => {
  let scope: ReturnType<typeof effectScope>
  let mode: ReturnType<typeof useLightweightMode>

  beforeEach(() => {
    vi.useFakeTimers()
    vi.clearAllMocks()
    platform.linux = false
    player.isPlaying = false
    settings.closeToTray = true
    settings.lightweightMode = true
    settings.persistNow.mockResolvedValue(true)
    settings.rememberLongFormProgress = false
    player.flushForTray.mockResolvedValue({ queue: null })
    player.pageNeeded = false
    listenTogether.isInSession = false
    playHistoryPage.needed = false
    settings.localLyricsApiEnabled = false
    currentLyrics.pending = false
    currentLyrics.improving = false
    biliParts.collection = null
    playHistory.listenedMs = null
    downloads.runningDownloadCount = 0
    scope = effectScope()
    mode = scope.run(() => useLightweightMode({
      view: () => ({ route: '/library', nowPlaying: false }),
      playHistoryListenedMs: () => playHistory.listenedMs,
      playHistoryStartedAtMs: () => null,
      syncDeadlines: () => ({ historyBatch: 1_234 }),
      playHistoryNeedsPage: () => playHistoryPage.needed,
    }))!
  })

  afterEach(() => {
    scope.stop()
    vi.useRealTimers()
  })

  async function settle() {
    await nextTick()
    await vi.advanceTimersByTimeAsync(1500)
  }

  it('describes the session for a reloaded page without handing it to the tray', () => {
    playHistory.listenedMs = 4_000
    expect(mode.reloadSession()).toMatchObject({
      snapshot: {
        route: '/library', nowPlaying: false, msUntilPlayCount: 12_000,
        playback: { generation: 7, roaming },
        playHistoryListenedMs: 4_000, syncDeadlines: { historyBatch: 1_234 },
      },
      playbackState: { queue: null, queueIndex: 2 },
      pendingStats: [{ receipt: 'r-1' }],
    })
    expect(stats.handOffToTray).not.toHaveBeenCalled()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('does not treat LAN room audio as the local session on reload', () => {
    lan.active = true
    expect(mode.reloadSession()).toBeNull()
    lan.active = false
    lan.starting = true
    expect(mode.reloadSession()).toBeNull()
    lan.starting = false
  })

  it('does not let a reloaded page take over the playback of an online room', () => {
    listenTogether.isInSession = true
    expect(mode.reloadSession()).toMatchObject({ snapshot: { playback: { generation: null } } })
  })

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
      snapshot: expect.objectContaining({ route: '/library', playback: { generation: 7, roaming } }),
    }))
  })

  it('keeps one Linux tray page across track transitions and releases after sustained idle', async () => {
    platform.linux = true
    player.isPlaying = true
    mode.enterTray()
    await settle()
    for (let i = 0; i < 8; i++) {
      await vi.advanceTimersByTimeAsync(180_000)
      player.isPlaying = false
      await settle()
      player.isLoadingAudio = true
      await settle()
      player.isLoadingAudio = false
      player.isPlaying = true
      await settle()
    }
    player.isPlaying = false
    await nextTick()
    await vi.advanceTimersByTimeAsync(59_999)
    expect(stats.handOffToTray).not.toHaveBeenCalled()
    expect(invoke).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(1)
    expect(invoke).toHaveBeenCalledOnce()
    expect(invoke).toHaveBeenCalledWith('release_main_window', expect.anything())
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

  it('waits until the login state has been read back after a rebuild', async () => {
    auth.statusChecked = false
    mode.enterTray()
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    auth.statusChecked = true
    await settle()
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('waits for multi-step page work and an open collection choice', async () => {
    let finish!: () => void
    const work = runPageWork(() => new Promise<void>(resolve => { finish = resolve }))
    mode.enterTray()
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    biliParts.collection = {}
    finish()
    await work
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    biliParts.collection = null
    await settle()
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('cancels a pending release when reopened during the flush', async () => {
    let finishSave!: (saved: boolean) => void
    settings.persistNow.mockReturnValueOnce(new Promise(resolve => { finishSave = resolve }))
    mode.enterTray()
    await settle()
    mode.cancelRelease()
    await nextTick()
    finishSave(true)
    await settle()
    expect(stats.handOffToTray).not.toHaveBeenCalled()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('gives the listening back to the page when the release is cancelled or refused', async () => {
    let finishStats!: () => void
    stats.handOffToTray.mockReturnValueOnce({
      saved: new Promise<void>(resolve => { finishStats = resolve }), msUntilPlayCount: 5_000, session: null,
    })
    mode.enterTray()
    await settle()
    mode.cancelRelease()
    await nextTick()
    finishStats()
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    expect(stats.resumeAfterTrayHandOff).toHaveBeenCalledOnce()

    invoke.mockResolvedValueOnce(false)
    mode.enterTray()
    await settle()
    expect(invoke).toHaveBeenCalledOnce()
    expect(stats.resumeAfterTrayHandOff).toHaveBeenCalledTimes(2)

    invoke.mockResolvedValueOnce(true)
    mode.cancelRelease()
    await nextTick()
    mode.enterTray()
    await settle()
    expect(invoke).toHaveBeenCalledTimes(2)
    expect(stats.resumeAfterTrayHandOff).toHaveBeenCalledTimes(2)
  })

  it('keeps the original page if the settings or queue could not be saved', async () => {
    settings.persistNow.mockResolvedValueOnce(false)
    mode.enterTray()
    await settle()
    mode.cancelRelease()
    await vi.advanceTimersByTimeAsync(120_000)
    player.flushForTray.mockResolvedValueOnce(null)
    mode.enterTray()
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    mode.cancelRelease()
    await vi.advanceTimersByTimeAsync(120_000)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('retries with a growing delay after a failed save', async () => {
    settings.persistNow.mockResolvedValueOnce(false).mockResolvedValueOnce(false)
    mode.enterTray()
    await nextTick()
    await vi.advanceTimersByTimeAsync(750)
    expect(settings.persistNow).toHaveBeenCalledOnce()
    await vi.advanceTimersByTimeAsync(1_999)
    expect(settings.persistNow).toHaveBeenCalledOnce()
    await vi.advanceTimersByTimeAsync(1)
    expect(settings.persistNow).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(4_999)
    expect(invoke).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(1)
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('keeps the page while the startup watchdog or Bilibili skipping still need it', async () => {
    player.pageNeeded = true
    mode.enterTray()
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    player.pageNeeded = false
    await settle()
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('fetches lyrics for other apps before releasing the page', async () => {
    settings.localLyricsApiEnabled = true
    currentLyrics.pending = true
    mode.enterTray()
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    // 已有歌词，逐字时间和译文还在路上
    currentLyrics.pending = false
    currentLyrics.improving = true
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    currentLyrics.improving = false
    await settle()
    expect(invoke).toHaveBeenCalledWith('release_main_window', expect.anything())
  })

  it('keeps the page while Bilibili history or a Listen Together connection needs it', async () => {
    playHistoryPage.needed = true
    listenTogether.isInSession = true
    mode.enterTray()
    await settle()
    playHistoryPage.needed = false
    await settle()
    expect(invoke).not.toHaveBeenCalled()
    listenTogether.isInSession = false
    await settle()
    expect(invoke).toHaveBeenCalledOnce()
  })

  it('hands platform listening, pending syncs and the long-form track to the native side', async () => {
    playHistory.listenedMs = 42_000
    settings.rememberLongFormProgress = true
    mode.enterTray()
    await settle()
    expect(invoke).toHaveBeenCalledWith('release_main_window', expect.objectContaining({
      snapshot: expect.objectContaining({
        playHistoryListenedMs: 42_000,
        longFormTrack: player.currentTrack,
        syncDeadlines: { historyBatch: 1_234 },
        msUntilPlayCount: 5_000,
        statsSettledAtMs: expect.any(Number),
        stagedUpdate: { latestVersion: '2.0.0' },
      }),
    }))
  })
})
