import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive } from 'vue'
import type { TrayRestore } from '@/modules/playback/playerState'
import type { TrackInfo } from '@/types/track'
import { usePlaybackStatsStore, type StatsSummary } from '@/stores/playbackStats'
import { createInvokeRouter, deferred, flushPromises, type Deferred } from './storeTestUtils'

interface PlayerStub {
  currentTrack: TrackInfo | null
  isPlaying: boolean
  isLoadingAudio: boolean
  positionMs: number
  lastSeekCommand: { seq: number }
  nativeTrackEndCount: number
  localPlaylistIdFor: (track: TrackInfo) => string | null
}

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('./storeTestUtils').createInvokeRouter> | null,
  player: null as PlayerStub | null,
  statsListener: null as (() => void) | null,
  listenReady: null as Promise<void> | null,
  unlistened: 0,
  activeListeners: new Set<() => void>(),
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (_event: string, handler: () => void) => {
    await mocks.listenReady
    mocks.statsListener = handler
    mocks.activeListeners.add(handler)
    return () => {
      mocks.unlistened++
      mocks.activeListeners.delete(handler)
      if (mocks.statsListener === handler) mocks.statsListener = null
    }
  },
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))

interface RecordedSession {
  track: { id: string; duration_ms: number; source: string; cover_url: string | null; sync_payload: unknown }
  listenedMs: number
  playCountIncrement: number
  localPlaylistId: string | null
}

function track(id: string, durationMs = 200_000): TrackInfo {
  return { id, title: `title ${id}`, artist: 'artist', album: '', durationMs, coverUrl: '', audioUrl: '', source: 'netease' }
}

function summary(period: StatsSummary['period'], totalPlayCount: number): StatsSummary {
  return { period, totalPlayCount, totalListenMs: totalPlayCount * 1000, trackCount: 1, items: [] }
}

describe('playbackStats store', () => {
  let router: ReturnType<typeof createInvokeRouter>
  let player: PlayerStub
  let sessions: RecordedSession[]

  const sum = (key: 'listenedMs' | 'playCountIncrement') => sessions.reduce((total, session) => total + session[key], 0)

  async function play(target: TrackInfo) {
    player.currentTrack = target
    player.isPlaying = true
    await flushPromises()
  }

  async function update(change: (state: PlayerStub) => void) {
    change(player)
    await flushPromises()
  }

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'performance'] })
    router = createInvokeRouter()
    mocks.router = router
    sessions = []
    router.on('record_playback_session', (args) => { sessions.push(args?.session as RecordedSession) })
    player = reactive<PlayerStub>({
      currentTrack: null,
      isPlaying: false,
      isLoadingAudio: false,
      positionMs: 0,
      lastSeekCommand: { seq: 0 },
      nativeTrackEndCount: 0,
      localPlaylistIdFor: (target: TrackInfo) => (target.id === 'netease:1' ? 'playlist-9' : null),
    })
    mocks.player = player
    mocks.statsListener = null
    mocks.listenReady = Promise.resolve()
    mocks.unlistened = 0
    mocks.activeListeners.clear()
    setActivePinia(createPinia())
  })

  afterEach(() => {
    usePlaybackStatsStore().detach()
    vi.useRealTimers()
  })

  describe('recording sessions', () => {
    it('reports wall-clock listening in backend track shape and counts one play past 30 seconds', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:1'))

      vi.advanceTimersByTime(31_000)
      await update(state => { state.currentTrack = track('netease:2') })

      expect(sum('listenedMs')).toBe(31_000)
      expect(sum('playCountIncrement')).toBe(1)
      expect(sessions[0]).toMatchObject({
        track: { id: 'netease:1', duration_ms: 200_000, source: 'netease', cover_url: null, sync_payload: null },
        localPlaylistId: 'playlist-9',
      })
      expect(sessions.every(session => session.track.id === 'netease:1')).toBe(true)
    })

    it('settles the current listen before reading the total of one song', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:1'))
      vi.advanceTimersByTime(12_000)
      const recordedAtRead: number[] = []
      router.on('get_track_playback_stat', (args) => {
        recordedAtRead.push(sum('listenedMs'))
        return { identityKey: 'k', id: (args?.track as { id: string }).id, playCount: 3 }
      })

      expect(await stats.trackTotal(track('netease:1'))).toMatchObject({ id: 'netease:1', playCount: 3 })
      expect(recordedAtRead).toEqual([12_000])
    })

    it('settles the current listen once before reading the plays of a whole playlist', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:1'))
      vi.advanceTimersByTime(12_000)
      router.on('get_tracks_playback_plays', (args) => {
        expect(sum('listenedMs')).toBe(12_000)
        return (args?.tracks as { id: string, duration_ms: number }[]).map(({ id, duration_ms: length }) => (
          id === 'netease:1' ? { playCount: 1, totalListenMs: length, lastPlayedAt: 5 } : null))
      })

      expect(await stats.trackPlays([track('netease:2'), track('netease:1')]))
        .toEqual([null, { playCount: 1, totalListenMs: 200_000, lastPlayedAt: 5 }])
    })

    it('records a short listen without a play when playback pauses', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))

      vi.advanceTimersByTime(10_000)
      await update(state => { state.isPlaying = false })
      vi.advanceTimersByTime(60_000)
      await update(state => { state.currentTrack = null })

      expect(sessions).toEqual([expect.objectContaining({ listenedMs: 10_000, playCountIncrement: 0, localPlaylistId: null })])
    })

    it('flushes every 15 seconds while playing so a crash loses at most one window', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))

      vi.advanceTimersByTime(16_000)

      expect(sessions).toEqual([expect.objectContaining({ listenedMs: 15_000, playCountIncrement: 0 })])
    })

    it('counts a natural track end as a play even when it was short', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))

      vi.advanceTimersByTime(5_000)
      player.nativeTrackEndCount++
      await flushPromises()

      expect(sessions).toEqual([expect.objectContaining({ listenedMs: 5_000, playCountIncrement: 1 })])
    })

    // 回归 #155：交叉淡化切歌、局域网房间换歌时 isPlaying 一直为 true，新歌曾经整首不计时
    it('keeps timing the next track when playback never reports a pause in between', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))
      vi.advanceTimersByTime(10_000)
      await update(state => { state.currentTrack = track('netease:4') })
      vi.advanceTimersByTime(40_000)
      player.nativeTrackEndCount++
      await flushPromises()

      const next = sessions.filter(session => session.track.id === 'netease:4')
      expect(next.reduce((total, session) => total + session.listenedMs, 0)).toBe(40_000)
      expect(next.reduce((total, session) => total + session.playCountIncrement, 0)).toBe(1)
      expect(sum('listenedMs')).toBe(50_000)
    })

    it('starts timing a crossfaded track only once it has loaded', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))
      vi.advanceTimersByTime(10_000)
      await update(state => { state.currentTrack = track('netease:4'); state.isLoadingAudio = true })
      vi.advanceTimersByTime(3_000)
      await update(state => { state.isLoadingAudio = false })
      vi.advanceTimersByTime(8_000)
      await stats.flushFinal()

      expect(sessions.map(session => [session.track.id, session.listenedMs])).toEqual([['netease:3', 10_000], ['netease:4', 8_000]])
    })

    it('counts a repeat-one loop but not a manual seek back to the start', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3', 20_000))

      await update(state => { state.positionMs = 19_000 })
      await update(state => { state.positionMs = 1_000 })
      expect(sum('playCountIncrement')).toBe(1)

      await update(state => { state.positionMs = 19_500 })
      await update(state => { state.lastSeekCommand = { seq: state.lastSeekCommand.seq + 1 } })
      await update(state => { state.positionMs = 500 })
      expect(sum('playCountIncrement')).toBe(1)
    })

    it('stops recording after detach and does not double count after re-attach', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      stats.attach()
      stats.detach()
      await play(track('netease:3'))
      vi.advanceTimersByTime(20_000)
      expect(sessions).toEqual([])

      stats.attach()
      await update(state => { state.isPlaying = false })
      await update(state => { state.isPlaying = true })
      vi.advanceTimersByTime(4_000)
      await update(state => { state.isPlaying = false })

      expect(sessions).toEqual([expect.objectContaining({ listenedMs: 4_000 })])
    })

    it('never lets a failed write disturb playback', async () => {
      router.set('record_playback_session', () => { throw new Error('db busy') })
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))
      vi.advanceTimersByTime(3_000)

      await update(state => { state.isPlaying = false })
      await stats.flushFinal()

      expect(router.callsOf('record_playback_session')).toHaveLength(1)
    })

    it('settles the current listen on demand', async () => {
      router.on('get_playback_stats_overview', () => [summary('all', 3)])
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))
      vi.advanceTimersByTime(5_000)

      await stats.flushAndRefresh()
      expect(sessions).toEqual([expect.objectContaining({ listenedMs: 5_000, playCountIncrement: 0 })])
      expect(stats.current.totalPlayCount).toBe(3)

      vi.advanceTimersByTime(2_000)
      await stats.flushFinal()
      expect(sessions.map(session => session.listenedMs)).toEqual([5_000, 2_000])
    })

    it('settles once when handing off to the tray and counts nothing more until the hand-off is undone', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:1'))
      vi.advanceTimersByTime(10_000)

      const handOff = stats.handOffToTray()
      await handOff.saved
      expect(handOff.msUntilPlayCount).toBe(20_000)
      expect(handOff.session).toMatchObject({ track: { id: 'netease:1' }, localPlaylistId: 'playlist-9' })
      // 页面销毁前的结算和周期落盘都交给原生端，不再重复计入
      vi.advanceTimersByTime(16_000)
      await stats.flushFinal()
      expect(sessions.map(session => session.listenedMs)).toEqual([10_000])

      // 原生端拒绝释放：这段收听仍由页面结算
      stats.resumeAfterTrayHandOff()
      await stats.flushFinal()
      expect(sessions.map(session => session.listenedMs)).toEqual([10_000, 16_000])
    })

    it('tells a reloaded page how much listening is left before the play counts', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))
      vi.advanceTimersByTime(12_000)
      await stats.flushFinal()
      expect(stats.msUntilPlayCount()).toBe(18_000)
      vi.advanceTimersByTime(18_000)
      await stats.flushFinal()
      expect(stats.msUntilPlayCount()).toBeNull()
      expect(sum('playCountIncrement')).toBe(1)
    })

    it('hands no session to the tray while paused', async () => {
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))
      await update(state => { state.isPlaying = false })
      expect(stats.handOffToTray().session).toBeNull()
    })
  })

  describe('summaries', () => {
    it('merges the overview by period and keeps the last good data on failure', async () => {
      router.on('get_playback_stats_overview', () => [summary('day', 1), summary('week', 2)], () => { throw 'db locked' })
      const stats = usePlaybackStatsStore()

      await stats.refresh()
      expect(stats.summaries.day.totalPlayCount).toBe(1)
      expect(stats.summaries.week.totalPlayCount).toBe(2)
      expect(stats.summaries.year).toEqual({ period: 'year', totalPlayCount: 0, totalListenMs: 0, trackCount: 0, items: [] })
      stats.activePeriod = 'week'
      expect(stats.current.totalPlayCount).toBe(2)

      await stats.refresh()
      expect(stats.summaries.day.totalPlayCount).toBe(1)
      expect(stats.loading).toBe(false)
      expect(stats.loadError).toBe('db locked')
    })

    it('clears the load error once a refresh succeeds', async () => {
      router.on('get_playback_stats_overview', () => { throw 'db locked' }, () => [summary('week', 2)])
      const stats = usePlaybackStatsStore()

      await stats.refresh()
      expect(stats.loadError).toBe('db locked')
      await stats.refresh()
      expect(stats.loadError).toBeNull()
    })

    it('reloads after clearing or removing tracks, and skips an empty removal', async () => {
      router.on('get_playback_stats_overview', () => [summary('all', 0)])
      router.on('clear_playback_stats', () => undefined)
      router.on('remove_playback_stats', () => undefined)
      const stats = usePlaybackStatsStore()

      await stats.removeTracks([])
      expect(router.calls).toEqual([])

      await stats.removeTracks(['netease:1|a'])
      await stats.clearAll()
      expect(router.calls.map(call => call.command)).toEqual([
        'remove_playback_stats', 'get_playback_stats_overview', 'clear_playback_stats', 'get_playback_stats_overview',
      ])
      expect(router.callsOf('remove_playback_stats')[0].args).toEqual({ identityKeys: ['netease:1|a'] })
    })

    it('keeps an open stats page current and stops once it closes', async () => {
      router.on('get_playback_stats_overview', () => [summary('all', sessions.length)])
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))
      vi.advanceTimersByTime(5_000)

      const stopLive = stats.watchLive()
      await flushPromises()
      expect(router.callsOf('get_playback_stats_overview')).toHaveLength(1)
      expect(stats.summaries.all.totalPlayCount).toBe(1)

      vi.advanceTimersByTime(5_000)
      player.nativeTrackEndCount++
      await flushPromises()
      expect(stats.summaries.all.totalPlayCount).toBe(2)

      stopLive()
      stopLive()
      vi.advanceTimersByTime(5_000)
      await update(state => { state.isPlaying = false })
      expect(sessions).toHaveLength(3)
      expect(router.callsOf('get_playback_stats_overview')).toHaveLength(2)
    })

    it('announces each recorded listen, but not the one a song asks to settle itself', async () => {
      router.on('get_track_playback_stat', () => null)
      const stats = usePlaybackStatsStore()
      stats.attach()
      await play(track('netease:3'))
      vi.advanceTimersByTime(5_000)
      await stats.trackTotal(track('netease:3'))
      expect(sessions).toHaveLength(1)
      expect(stats.recorded).toBe(0)

      vi.advanceTimersByTime(5_000)
      player.nativeTrackEndCount++
      await flushPromises()
      expect(stats.recorded).toBe(1)
    })

    // 暂停时刷新统计页：之后没有新的收听来触发刷新，重发的那段入账后要自己更新
    it('shows the listening resent after a reload, keeping when it was settled', async () => {
      const resent = {
        track: {}, listenedMs: 900, playCountIncrement: 1, localPlaylistId: null, receipt: 'old-1', settledAtMs: 1_000,
      }
      const delivery: Deferred<null> = deferred<null>()
      router.set('record_playback_session', () => delivery.promise)
      router.on('get_playback_stats_overview', () => [summary('all', 0)], () => [summary('all', 1)])
      const stats = usePlaybackStatsStore()
      const stopLive = stats.watchLive()
      stats.attach({ snapshot: { playback: {} }, pageReload: { pendingStats: [resent] } } as unknown as TrayRestore)
      await flushPromises()
      expect(stats.summaries.all.totalPlayCount).toBe(0)
      // 再次刷新时仍按最初结算的时刻重发
      expect(stats.unconfirmedSessions()).toEqual([resent])

      delivery.resolve(null)
      await flushPromises()
      expect(stats.summaries.all.totalPlayCount).toBe(1)
      expect(stats.unconfirmedSessions()).toEqual([])
      stopLive()
    })

    it('does not reread the stats when a write failed', async () => {
      router.on('get_playback_stats_overview', () => [summary('all', 0)])
      router.set('record_playback_session', () => { throw new Error('db busy') })
      const stats = usePlaybackStatsStore()
      stats.attach()
      const stopLive = stats.watchLive()
      await play(track('netease:3'))
      vi.advanceTimersByTime(5_000)
      await update(state => { state.isPlaying = false })
      expect(router.callsOf('get_playback_stats_overview')).toHaveLength(1)
      expect(stats.recorded).toBe(0)
      stopLive()
    })

    it('refreshes when the backend announces new stats', async () => {
      router.on('get_playback_stats_overview', () => [summary('all', 7)])
      const stats = usePlaybackStatsStore()
      stats.attach()
      await flushPromises()

      mocks.statsListener!()
      await flushPromises()

      expect(stats.summaries.all.totalPlayCount).toBe(7)
    })

    // 回归：旧注册在重新 attach 之后才完成时曾被保留，一次后端事件触发两次刷新（MK-05）
    it('keeps a single listener across attach, detach, and attach before registration finishes', async () => {
      router.on('get_playback_stats_overview', () => [summary('all', 3)])
      const ready: Deferred<void> = deferred<void>()
      mocks.listenReady = ready.promise
      const stats = usePlaybackStatsStore()

      stats.attach()
      stats.detach()
      stats.attach()
      ready.resolve()
      await flushPromises()

      expect(mocks.activeListeners.size).toBe(1)
      for (const handler of mocks.activeListeners) handler()
      await flushPromises()
      expect(router.callsOf('get_playback_stats_overview')).toHaveLength(1)
    })

    it('keeps the newest overview when refresh responses arrive out of order', async () => {
      const first: Deferred<StatsSummary[]> = deferred<StatsSummary[]>()
      const second: Deferred<StatsSummary[]> = deferred<StatsSummary[]>()
      router.on('get_playback_stats_overview', () => first.promise, () => second.promise)
      const stats = usePlaybackStatsStore()

      const older = stats.refresh()
      const newer = stats.refresh()
      second.resolve([summary('all', 2)])
      await newer
      expect(stats.loading).toBe(false)
      first.resolve([summary('all', 1)])
      await older

      expect(stats.summaries.all.totalPlayCount).toBe(2)
      expect(stats.loading).toBe(false)
    })

    it('drops a listener that finished registering after detach', async () => {
      const ready: Deferred<void> = deferred<void>()
      mocks.listenReady = ready.promise
      const stats = usePlaybackStatsStore()

      stats.attach()
      stats.detach()
      ready.resolve()
      await flushPromises()

      expect(mocks.unlistened).toBe(1)
      expect(mocks.statsListener).toBeNull()
    })
  })
})
