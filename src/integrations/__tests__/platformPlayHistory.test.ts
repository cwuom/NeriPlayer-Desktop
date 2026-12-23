import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, reactive } from 'vue'
import type { TrackInfo } from '@/types/track'
import {
  PlatformPlayHistoryReporter,
  watchPlatformPlayHistory,
  type NeteaseScrobbleRequest,
} from '@/modules/playHistory/platformPlayHistoryReporter'
import { PlatformPlayReportTracker } from '@/modules/playHistory/platformPlayReportTracker'

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))
vi.mock('@/stores/auth', () => ({ AUTH_CHANGED_EVENT: 'neri:auth-changed' }))
vi.mock('@/stores/player', () => ({ usePlayerStore: vi.fn() }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: vi.fn() }))

import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import {
  installPlatformPlayHistorySync, playHistoryNeedsPage, playHistoryPlayerState, playHistoryPort, subscribePlayHistoryAccountChanges, type PlayHistoryPlayerSource,
} from '../platformPlayHistory'

const changed = (target: EventTarget, platform: unknown, accountChanged?: boolean) =>
  target.dispatchEvent(new CustomEvent('neri:auth-changed', { detail: { platform, accountChanged } }))

describe('subscribePlayHistoryAccountChanges', () => {
  it('maps NetEase and Bilibili account changes and ignores the others', () => {
    const target = new EventTarget()
    const seen: string[] = []
    const stop = subscribePlayHistoryAccountChanges(platform => seen.push(platform), target)

    changed(target, 'netease')
    changed(target, 'bilibili')
    changed(target, 'youtube')
    changed(target, 'constructor')
    changed(target, undefined)
    expect(seen).toEqual(['netease', 'bili'])

    stop()
    changed(target, 'netease')
    expect(seen).toEqual(['netease', 'bili'])
  })

  it('ignores broadcasts that keep the same account', () => {
    const target = new EventTarget()
    const seen: string[] = []
    subscribePlayHistoryAccountChanges(platform => seen.push(platform), target)

    // 补齐账号资料、导入不含账号的配置
    changed(target, 'netease', false)
    changed(target, 'bilibili', false)
    changed(target, 'netease', true)
    expect(seen).toEqual(['netease'])
  })
})

describe('playHistoryPlayerState', () => {
  const song = (id: number): TrackInfo =>
    ({ id: `netease:${id}`, title: `n${id}`, artist: 'a', album: 'Netease', durationMs: 240_000, coverUrl: '', audioUrl: '', source: 'netease' })

  it('does not treat a track that is still loading as playing', () => {
    const base = { currentTrack: song(1), isPlaying: true, positionMs: 3_000 }
    expect(playHistoryPlayerState({ ...base, isLoadingAudio: false })).toEqual({ track: song(1), playing: true, positionMs: 3_000 })
    expect(playHistoryPlayerState({ ...base, isLoadingAudio: true }).playing).toBe(false)
    expect(playHistoryPlayerState({ ...base, isPlaying: false, isLoadingAudio: false }).playing).toBe(false)
  })

  it('a crossfade load does not push a short listen over the netease threshold', async () => {
    let elapsed = 0
    const scrobbles: NeteaseScrobbleRequest[] = []
    const player = reactive<PlayHistoryPlayerSource>({ currentTrack: song(1), isPlaying: true, isLoadingAudio: false, positionMs: 0 })
    const created: PlatformPlayHistoryReporter[] = []
    const stop = watchPlatformPlayHistory(
      { flags: () => ({ netease: true, bili: false, server: false }), player: () => playHistoryPlayerState(player) },
      () => {
        const reporter = new PlatformPlayHistoryReporter({
          port: {
            beginSession: async () => 1,
            endSession: async () => undefined,
            scrobbleNetease: async request => { scrobbles.push(request) },
            resolveBiliTarget: async () => null,
            reportBiliProgress: async () => undefined,
            scrobbleServer: async () => undefined,
          },
          songKey: track => track.id,
          newTracker: () => new PlatformPlayReportTracker<TrackInfo>({ songKey: track => track.id, durationMs: track => track.durationMs, now: () => elapsed }),
        })
        created.push(reporter)
        return reporter
      },
    )
    const step = async (ms: number, patch: Partial<PlayHistoryPlayerSource>) => {
      elapsed += ms
      Object.assign(player, patch)
      await nextTick()
    }

    await step(40_000, { positionMs: 40_000 })
    // 交叉淡入：选中项已换成 2，播放器保持在播，新歌加载了 6 秒
    await step(0, { currentTrack: song(2), positionMs: 0, isLoadingAudio: true })
    await step(6_000, { positionMs: 0 })
    await step(0, { isLoadingAudio: false })
    await step(25_000, { positionMs: 25_000 })
    await step(0, { currentTrack: song(3), positionMs: 0 })
    await created[0]!.idle()

    expect(scrobbles.map(request => [request.songId, request.listenedSec])).toEqual([[1, 40]])
    stop()
  })
})

describe('playHistoryPort', () => {
  it('reports server songs without opening a platform session', async () => {
    invokeMock.mockReset()
    invokeMock.mockResolvedValue(undefined)

    expect(await playHistoryPort.beginSession('server')).toBe(0)
    await playHistoryPort.endSession('server', 0)
    expect(invokeMock).not.toHaveBeenCalled()

    await playHistoryPort.scrobbleServer('subsonic:v1:id:c29uZw', 1_700_000_000_000)
    expect(invokeMock).toHaveBeenCalledWith('scrobble_subsonic_song', {
      trackId: 'subsonic:v1:id:c29uZw', startedAtMs: 1_700_000_000_000, submission: true,
    })
  })

  it('resolves a Bilibili part with the same song-name hints as playback', async () => {
    invokeMock.mockResolvedValueOnce({ aid: null, bvid: 'BV1xx411c7mD', cid: 22 })
    const track = {
      id: 'bilibili:BV1xx411c7mD', title: 'Shown name', artist: 'artist', album: 'Bilibili',
      durationMs: 180_000, coverUrl: '', audioUrl: '', source: 'bilibili',
      syncPayload: { name: 'Part two' },
    } as TrackInfo

    await playHistoryPort.resolveBiliTarget(track)

    expect(invokeMock).toHaveBeenCalledWith('resolve_bili_play_history_target', expect.objectContaining({
      bvid: 'BV1xx411c7mD', hints: { title: 'Part two', legacyId: true },
    }))
  })
})

describe('playHistoryNeedsPage', () => {
  const video = { id: 'bilibili:BV17x411w7KC', title: 'v', artist: 'up', album: '', durationMs: 1, coverUrl: '', audioUrl: '', source: 'bilibili' }

  function given(biliPlayHistorySyncEnabled: boolean, currentTrack: unknown) {
    vi.mocked(useSettingsStore).mockReturnValue({ biliPlayHistorySyncEnabled } as never)
    vi.mocked(usePlayerStore).mockReturnValue({ currentTrack } as never)
    return playHistoryNeedsPage()
  }

  it('keeps the page only while a bilibili video reports its progress', () => {
    expect(given(true, video)).toBe(true)
    expect(given(false, video)).toBe(false)
    expect(given(true, { ...video, id: '1', source: 'netease' })).toBe(false)
    expect(given(true, null)).toBe(false)
  })
})

describe('installPlatformPlayHistorySync after a lightweight rebuild', () => {
  const song = (id: number, durationMs: number): TrackInfo =>
    ({ id: `netease:${id}`, title: `n${id}`, artist: 'a', album: 'Netease', durationMs, coverUrl: '', audioUrl: '', source: 'netease' })
  const player = reactive({
    currentTrack: null as TrackInfo | null, isPlaying: true, isLoadingAudio: false, positionMs: 0,
    nativeTrackEndCount: 0, nativeTrackEndPositionMs: 0,
  })
  let stop = () => {}

  const scrobbled = async () => {
    await vi.waitFor(() => expect(invokeMock).toHaveBeenCalledWith('begin_play_history_session', { platform: 'netease' }))
    await new Promise(resolve => setTimeout(resolve, 0))
    return invokeMock.mock.calls.filter(([command]) => command === 'scrobble_netease_play').map(([, args]) => args.songId)
  }

  beforeEach(() => {
    vi.stubGlobal('window', new EventTarget())
    invokeMock.mockReset()
    invokeMock.mockImplementation(async (command: string) => (command === 'begin_play_history_session' ? 1 : true))
    Object.assign(player, { currentTrack: song(1, 20_000), positionMs: 0, nativeTrackEndCount: 0, nativeTrackEndPositionMs: 0 })
    vi.mocked(usePlayerStore).mockReturnValue(player as unknown as ReturnType<typeof usePlayerStore>)
    vi.mocked(useSettingsStore).mockReturnValue(
      { neteasePlayHistorySyncEnabled: true, biliPlayHistorySyncEnabled: false } as ReturnType<typeof useSettingsStore>,
    )
  })
  afterEach(() => {
    stop()
    vi.unstubAllGlobals()
  })

  it('reports a short song that was already at its end when the page came back', async () => {
    player.positionMs = 19_900
    stop = installPlatformPlayHistorySync(19_900)
    Object.assign(player, { currentTrack: song(2, 200_000), positionMs: 0 })
    await nextTick()
    expect(await scrobbled()).toEqual([1])
  })

  it('reports a short song that ended while the page was still being rebuilt', async () => {
    player.positionMs = 12_000
    stop = installPlatformPlayHistorySync(12_000)
    // 重建期间播完：页面的进度停在 12 秒，曲终通知带来真正的终点，同一时刻切到下一首
    Object.assign(player, { nativeTrackEndPositionMs: 19_900, nativeTrackEndCount: 1 })
    Object.assign(player, { currentTrack: song(2, 200_000), positionMs: 0 })
    await nextTick()
    expect(await scrobbled()).toEqual([1])
  })

  it('does not treat a short song skipped halfway as played', async () => {
    player.positionMs = 12_000
    stop = installPlatformPlayHistorySync(12_000)
    Object.assign(player, { currentTrack: song(2, 200_000), positionMs: 0 })
    await nextTick()
    expect(await scrobbled()).toEqual([])
  })

  it('stops listening for track ends once uninstalled', async () => {
    installPlatformPlayHistorySync(12_000)()
    Object.assign(player, { nativeTrackEndPositionMs: 19_900, nativeTrackEndCount: 1 })
    expect(await scrobbled()).toEqual([])
  })
})
