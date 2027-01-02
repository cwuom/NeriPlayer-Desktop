import { beforeEach, describe, expect, it, vi } from 'vitest'
import { computed, ref, shallowReactive, shallowRef } from 'vue'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import type { TrayPlaybackState, TrayRestore } from '@/modules/playback/playerState'
import { createTrayHandoff, type TrayHandoffContext } from '@/stores/player/trayHandoff'
import type { TrackInfo } from '@/types/track'

const userData = vi.hoisted(() => ({ trayRestore: undefined as TrayRestore | undefined }))
vi.mock('@/modules/persistence/userData', () => ({ preloadedUserData: () => userData }))

function track(id: string, extra: Partial<TrackInfo> = {}): TrackInfo {
  return { id, title: id, artist: 'artist', album: '', durationMs: 180_000, coverUrl: '', audioUrl: '', ...extra }
}

function setup(tracks: TrackInfo[] = [track('a'), track('b')], index = 0) {
  const request = { token: 7, loadedToken: 7, needsReload: false, needsFreshUrl: false, downloadPath: null as string | null, resolvedAt: 0, rate: 1 }
  let localSource: TrayPlaybackState['localPlaylistSource'] = null
  const ctx = {
    settings: { biliSponsorBlockEnabled: false },
    isPlaying: ref(true),
    currentTrack: ref<TrackInfo | null>(tracks[index] ?? null),
    positionMs: ref(0),
    durationMs: ref(0),
    queue: ref(tracks),
    queueIndex: ref(index),
    queueSelectionNeedsPlayback: ref(false),
    nextQueueOffset: ref<0 | 1>(1),
    repeatMode: ref('off'),
    shuffleEnabled: ref(false),
    shuffleBag: ref<number[]>([]),
    shuffleHistory: ref<number[]>([]),
    shuffleFuture: ref<number[]>([]),
    volume: ref(1),
    isLoadingAudio: ref(false),
    hasPlaybackSession: ref(true),
    audioInfo: ref(null),
    isPlayingFromDownload: ref(false),
    isPlayingFromCache: ref(false),
    currentStreamUrl: ref<string | null>(null),
    loadedPlaybackTrackKey: ref<string | null>(null),
    currentBiliVideoSkipTarget: ref(null),
    startupPending: shallowRef(false),
    audioFileMutations: shallowReactive(new Map<string, unknown>()),
    biliSkipRules: () => [],
    request: {
      token: () => request.token,
      loadedToken: () => request.loadedToken,
      needsReload: () => request.needsReload,
      needsFreshUrl: () => request.needsFreshUrl,
      source: () => ({ downloadPath: request.downloadPath, resolvedAt: request.resolvedAt }),
      markNeedsReload: () => { request.needsReload = true },
      markNeedsFreshUrl: () => { request.needsFreshUrl = true },
      adopt: (generation: number, source: { downloadPath: string | null; resolvedAt: number }) => {
        Object.assign(request, { token: generation, loadedToken: generation, needsReload: false, ...source })
      },
      abandon: vi.fn(),
    },
    localPlaylistSource: {
      snapshot: () => localSource,
      restore: (saved: typeof localSource) => { localSource = saved },
    },
    currentRenderedPosition: () => 42_000,
    selectedTrackPosition: () => 5_000,
    setRenderedPosition: vi.fn((position: number) => position),
    startInterpolationFromRenderedPosition: vi.fn(),
    pendingReplayIndex: () => -1,
    insertQueueNext: vi.fn(),
    heartbeatSession: () => ({ enabled: true, insertedKeys: ['b'] }),
    restoreHeartbeatState: vi.fn(),
    setResolvedStreamUrls: vi.fn(),
    prepareBiliVideoSkipTrack: vi.fn(),
    playbackRate: () => request.rate,
    maybePrefetchNext: vi.fn(),
    readPlaybackAudioInfo: vi.fn(),
    applyPersistedSettings: vi.fn(async () => {}),
  }
  const handoff = createTrayHandoff(ctx as unknown as TrayHandoffContext)
  return { ctx, request, handoff, setLocalSource: (saved: typeof localSource) => { localSource = saved } }
}

function restoreOf(playback: TrayPlaybackState, overrides: Partial<TrayRestore> = {}): TrayRestore {
  return {
    snapshot: { route: '/', nowPlaying: false, playback, msUntilPlayCount: null, statsSettledAtMs: 0, playHistoryListenedMs: null, longFormTrack: null, syncDeadlines: {} },
    loadedGeneration: playback.generation,
    positionMs: 90_000,
    durationMs: 200_000,
    isPlaying: true,
    ended: false,
    elapsedMs: 0,
    hidden: true,
    ...overrides,
  }
}

beforeEach(() => {
  userData.trayRestore = undefined
})

describe('tray hand-off snapshot', () => {
  it('records the loaded request and the local playlist the queue came from', () => {
    const { handoff, setLocalSource } = setup()
    setLocalSource({ id: 'mix', members: ['a', 'b'] })
    expect(handoff.trayPlaybackState()).toMatchObject({
      trackKey: loadedPlaybackTrackKey(track('a')), detachedTrack: null, generation: 7, positionMs: 42_000,
      localPlaylistSource: { id: 'mix', members: ['a', 'b'] },
    })
  })

  it('leaves out the generation while the engine still has to load the track', () => {
    const { handoff, request } = setup()
    request.needsReload = true
    expect(handoff.trayPlaybackState().generation).toBeNull()
  })

  it('remembers that the paused song needs a new address, but not for the song that replaced it', () => {
    const { ctx, handoff, request } = setup()
    expect(handoff.trayPlaybackState().needsFreshUrl).toBe(false)
    Object.assign(request, { needsReload: true, needsFreshUrl: true })
    ctx.isPlaying.value = false
    expect(handoff.trayPlaybackState().needsFreshUrl).toBe(true)
    ctx.queueSelectionNeedsPlayback.value = true
    expect(handoff.trayPlaybackState().needsFreshUrl).toBe(false)
  })

  it('does not hand the removed song over as the paused one that replaced it', () => {
    const { ctx, handoff } = setup()
    ctx.queueSelectionNeedsPlayback.value = true
    // 被移除的那首还在响：引擎照旧交接
    expect(handoff.trayPlaybackState()).toMatchObject({ generation: 7, positionMs: 42_000 })
    ctx.isPlaying.value = false
    expect(handoff.trayPlaybackState()).toMatchObject({ generation: null, positionMs: 5_000 })
  })

  it('keeps a playing track that is no longer in its queue slot', () => {
    const playing = track('a')
    const { ctx, handoff } = setup([track('b')], 0)
    ctx.currentTrack.value = playing
    ctx.queueIndex.value = -1
    expect(handoff.trayPlaybackState().detachedTrack).toEqual(playing)
    ctx.queue.value = []
    expect(handoff.trayPlaybackState().detachedTrack).toEqual(playing)
  })

  it('has nothing to hand over without a current track', () => {
    const { ctx, handoff } = setup([], -1)
    ctx.currentTrack.value = null
    expect(handoff.trayPlaybackState()).toMatchObject({ trackKey: null, detachedTrack: null })
  })
})

describe('restoring a released page', () => {
  it('adopts the running engine request with its source and position', () => {
    const before = setup()
    before.request.downloadPath = '/music/a.flac'
    before.request.resolvedAt = 1234
    before.setLocalSource({ id: 'mix', members: ['a'] })
    const saved = before.handoff.trayPlaybackState()

    const after = setup()
    after.request.token = 99
    after.request.needsReload = true
    userData.trayRestore = restoreOf(saved)
    after.handoff.restoreOnStartup()

    expect(after.request).toMatchObject({ token: 7, loadedToken: 7, needsReload: false, downloadPath: '/music/a.flac', resolvedAt: 1234 })
    expect(after.ctx.isPlayingFromDownload.value).toBe(true)
    expect(after.ctx.durationMs.value).toBe(200_000)
    expect(after.ctx.setRenderedPosition).toHaveBeenCalledWith(90_000)
    expect(after.ctx.startInterpolationFromRenderedPosition).toHaveBeenCalled()
    expect(after.ctx.readPlaybackAudioInfo).toHaveBeenCalledWith(7)
    expect(after.ctx.localPlaylistSource.snapshot()).toEqual({ id: 'mix', members: ['a'] })
    expect(after.ctx.applyPersistedSettings).not.toHaveBeenCalled()
  })

  it('keeps the ended flag so the last track-ended event still advances the queue', () => {
    const before = setup()
    const saved = { ...before.handoff.trayPlaybackState(), streamUrl: 'https://cdn/a', audioInfo: { codec: 'flac' } as never }
    const after = setup()
    userData.trayRestore = restoreOf(saved, { isPlaying: false, ended: true, durationMs: 0 })
    after.handoff.restoreOnStartup()
    expect(after.ctx.isPlaying.value).toBe(true)
    expect(after.ctx.durationMs.value).toBe(180_000)
    expect(after.ctx.setResolvedStreamUrls).toHaveBeenCalledWith(['https://cdn/a'])
    expect(after.ctx.readPlaybackAudioInfo).not.toHaveBeenCalled()
    expect(after.ctx.startInterpolationFromRenderedPosition).not.toHaveBeenCalled()
  })

  it('brings back a detached track and keeps the queue selection empty', () => {
    const playing = track('a')
    const before = setup([track('b')], 0)
    before.ctx.currentTrack.value = playing
    before.ctx.queueIndex.value = -1
    const saved = before.handoff.trayPlaybackState()

    // 数据库恢复找不到 A，会先选中 B
    const after = setup([track('b')], 0)
    userData.trayRestore = restoreOf(saved)
    after.handoff.restoreOnStartup()
    expect(after.ctx.currentTrack.value).toEqual(playing)
    expect(after.ctx.queueIndex.value).toBe(-1)
    expect(after.request.loadedToken).toBe(7)
  })

  it('only restores the position when the engine moved on to another request', () => {
    const before = setup()
    const saved = { ...before.handoff.trayPlaybackState(), replayCurrentNext: true, repeatMode: 'one' as const }
    const after = setup()
    userData.trayRestore = restoreOf(saved, { loadedGeneration: 8 })
    after.handoff.restoreOnStartup()
    expect(after.ctx.setRenderedPosition).toHaveBeenCalledWith(42_000)
    expect(after.ctx.repeatMode.value).toBe('one')
    expect(after.ctx.insertQueueNext).toHaveBeenCalledWith(after.ctx.currentTrack.value)
    expect(after.ctx.restoreHeartbeatState).toHaveBeenCalledWith({ enabled: true, insertedKeys: ['b'] })
    expect(after.ctx.prepareBiliVideoSkipTrack).not.toHaveBeenCalled()
  })

  it('falls back to the cold-start heartbeat state for a snapshot without one', () => {
    const before = setup()
    const { heartbeat: _omitted, ...saved } = before.handoff.trayPlaybackState()
    const after = setup()
    userData.trayRestore = restoreOf(saved)
    after.handoff.restoreOnStartup()
    expect(after.ctx.restoreHeartbeatState).toHaveBeenCalledWith(null)
  })

  it('ignores a snapshot for a different track', () => {
    const before = setup([track('z')], 0)
    const after = setup()
    userData.trayRestore = restoreOf(before.handoff.trayPlaybackState())
    after.handoff.restoreOnStartup()
    expect(after.ctx.setRenderedPosition).not.toHaveBeenCalled()
    expect(after.request.token).toBe(7)
  })

  it('restores only the play order when nothing was playing', () => {
    const before = setup([], -1)
    before.ctx.currentTrack.value = null
    const saved = { ...before.handoff.trayPlaybackState(), shuffleEnabled: true }
    const after = setup([], -1)
    after.ctx.currentTrack.value = null
    userData.trayRestore = restoreOf(saved)
    after.handoff.restoreOnStartup()
    expect(after.ctx.shuffleEnabled.value).toBe(true)
    expect(after.ctx.setRenderedPosition).not.toHaveBeenCalled()
  })

  // 回归 #155：F5 之后歌还在放，界面却显示暂停
  it('picks up the running engine after the page is reloaded', () => {
    const saved = setup().handoff.trayPlaybackState()
    const after = setup()
    after.ctx.isPlaying.value = false
    after.request.token = 99
    userData.trayRestore = restoreOf(saved, { pageReload: { pendingStats: [] }, hidden: false })
    after.handoff.restoreOnStartup()
    expect(after.ctx.isPlaying.value).toBe(true)
    expect(after.request.token).toBe(7)
    expect(after.ctx.request.abandon).not.toHaveBeenCalled()
  })

  it('stops the old page request when a reload interrupted loading', () => {
    const before = setup()
    before.request.token = 8
    const saved = before.handoff.trayPlaybackState()
    expect(saved.generation).toBeNull()

    const reloaded = setup()
    reloaded.ctx.isPlaying.value = false
    userData.trayRestore = restoreOf(saved, { pageReload: { pendingStats: [] }, hidden: false, loadedGeneration: null })
    reloaded.handoff.restoreOnStartup()
    expect(reloaded.ctx.request.abandon).toHaveBeenCalledOnce()
    expect(reloaded.ctx.isPlaying.value).toBe(false)

    // 从托盘重建时引擎由原生端照看，不在这里停
    const rebuilt = setup()
    userData.trayRestore = restoreOf(saved, { loadedGeneration: null })
    rebuilt.handoff.restoreOnStartup()
    expect(rebuilt.ctx.request.abandon).not.toHaveBeenCalled()
  })

  it('looks up the next song again once a playing song is taken over', () => {
    const before = setup()
    const playing = setup()
    userData.trayRestore = restoreOf(before.handoff.trayPlaybackState())
    playing.handoff.restoreOnStartup()
    expect(playing.ctx.maybePrefetchNext).toHaveBeenCalledOnce()
    const paused = setup()
    userData.trayRestore = restoreOf(before.handoff.trayPlaybackState(), { isPlaying: false })
    paused.handoff.restoreOnStartup()
    expect(paused.ctx.maybePrefetchNext).not.toHaveBeenCalled()
  })

  it('applies the persisted playback settings on a normal start', () => {
    const { ctx, handoff } = setup()
    handoff.restoreOnStartup()
    expect(ctx.applyPersistedSettings).toHaveBeenCalledOnce()
  })
})

describe('keeping the page for playback work', () => {
  it('waits for the startup watchdog', () => {
    const { ctx, handoff } = setup()
    expect(handoff.needsPageForPlayback()).toBe(false)
    ctx.startupPending.value = true
    expect(handoff.needsPageForPlayback()).toBe(true)
  })

  it('stays until tag edits and file deletions finish', () => {
    const { ctx, handoff } = setup()
    const needsPage = computed(() => handoff.needsPageForPlayback())
    expect(needsPage.value).toBe(false)
    ctx.audioFileMutations.set('/music/a.flac', {})
    expect(needsPage.value).toBe(true)
    ctx.audioFileMutations.delete('/music/a.flac')
    expect(needsPage.value).toBe(false)
  })

  it('stays for the last seconds of a song, measured in listening time', () => {
    const { ctx, request, handoff } = setup()
    ctx.durationMs.value = 200_000
    ctx.positionMs.value = 170_000
    expect(handoff.needsPageForPlayback()).toBe(false)
    request.rate = 2
    ctx.positionMs.value = 170_001
    expect(handoff.needsPageForPlayback()).toBe(true)
    request.rate = 1
    ctx.positionMs.value = 180_000
    expect(handoff.needsPageForPlayback()).toBe(true)
    ctx.isPlaying.value = false
    expect(handoff.needsPageForPlayback()).toBe(false)
  })

  it('stays while Bilibili segments may be skipped', () => {
    const { ctx, handoff } = setup([track('bilibili:BV1xx411c7mD', { source: 'bilibili' })], 0)
    expect(handoff.needsPageForPlayback()).toBe(false)
    ctx.settings.biliSponsorBlockEnabled = true
    expect(handoff.needsPageForPlayback()).toBe(true)
    ctx.currentTrack.value = null
    expect(handoff.needsPageForPlayback()).toBe(false)
  })
})
