import { describe, expect, it, vi } from 'vitest'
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
  playHistoryNeedsPage, playHistoryPlayerState, playHistoryPort, subscribePlayHistoryAccountChanges, type PlayHistoryPlayerSource,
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
      { flags: () => ({ netease: true, bili: false }), player: () => playHistoryPlayerState(player) },
      () => {
        const reporter = new PlatformPlayHistoryReporter({
          port: {
            beginSession: async () => 1,
            endSession: async () => undefined,
            scrobbleNetease: async request => { scrobbles.push(request) },
            resolveBiliTarget: async () => null,
            reportBiliProgress: async () => undefined,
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
