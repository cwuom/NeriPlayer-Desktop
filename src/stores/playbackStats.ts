import { defineStore } from 'pinia'
import { computed, ref, shallowRef, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { toBackendTrack } from '@/modules/lyrics/syncTrackPayload'
import type { PlaybackSessionInput, TrayRestore } from '@/modules/playback/playerState'
import {
  PLAYBACK_STATS_PERIODIC_FLUSH_MS,
  PlaybackStatsTracker,
  type PlaybackStatsSnapshot,
  type StatsTrackKey,
} from '@/modules/playback/playbackStatsTracker'
import { createLogger } from '@/utils/logger'

const log = createLogger('playbackStats')

export type StatsPeriod = 'day' | 'week' | 'month' | 'year' | 'all'

export const STATS_PERIODS: StatsPeriod[] = ['day', 'week', 'month', 'year', 'all']

export interface TrackStat {
  identityKey: string
  id: string
  name: string
  artist: string
  album: string
  albumId: string
  coverUrl: string | null
  mediaUri: string | null
  durationMs: number
  totalListenMs: number
  playCount: number
  lastPlayedAt: number
  firstPlayedAt: number
}

/** 一首歌一共听了多少，歌单按播放情况排序用 */
export type TrackPlays = Pick<TrackStat, 'playCount' | 'totalListenMs' | 'lastPlayedAt'>

export interface StatsSummary {
  period: StatsPeriod
  totalPlayCount: number
  totalListenMs: number
  trackCount: number
  items: TrackStat[]
  /** 本期 0..23 时的收听毫秒数；旧版后端没有这个字段 */
  hourListenMs?: number[]
}

interface TrackedPlayback extends StatsTrackKey {
  track: TrackInfo
  /** 开始播放时队列来源的本地歌单；中途换了队列也算回原歌单 */
  localPlaylistId: string | null
}

function emptySummary(period: StatsPeriod): StatsSummary {
  return { period, totalPlayCount: 0, totalListenMs: 0, trackCount: 0, items: [] }
}

export const usePlaybackStatsStore = defineStore('playbackStats', () => {
  // 五个时间范围合起来有几千条记录，每次都整份替换：不做深层响应式，否则排序、汇总每读一个字段都要过一层代理
  const summaries = shallowRef<Record<StatsPeriod, StatsSummary>>({
    day: emptySummary('day'),
    week: emptySummary('week'),
    month: emptySummary('month'),
    year: emptySummary('year'),
    all: emptySummary('all'),
  })
  const loading = ref(false)
  /** 播放中每入库一段收听加一；打开着的单曲统计据此重新读取 */
  const recorded = ref(0)
  // 最近一次刷新失败的原因；页面据此区分“加载失败”和“确实没有数据”
  const loadError = ref<string | null>(null)
  const activePeriod = ref<StatsPeriod>('all')
  const current = computed(() => summaries.value[activePeriod.value])

  const tracker = new PlaybackStatsTracker<TrackedPlayback>()
  let attached = false
  // 每次 attach 换一个代次：listen 是异步注册的，旧代次晚到的注册必须立即注销
  let attachGeneration = 0
  let refreshSequence = 0
  let flushTimer: ReturnType<typeof setInterval> | null = null
  // 轻量模式交给原生端之后，页面销毁前不再结算，同一段收听不会计入两次
  let handedOffToTray = false
  // 打开着的统计页数量：入库后立即重新读取，否则页面一直停在打开那一刻的数字
  let liveViews = 0
  // 已上报、原生端还没确认的收听，按编号存放。页面这时离开就交给重新加载的页面重发
  const unconfirmed = new Map<string, PlaybackSessionInput>()
  const receiptPrefix = Date.now().toString(36)
  let receiptSequence = 0

  /** 返回是否已入库 */
  async function send(session: PlaybackSessionInput): Promise<boolean> {
    unconfirmed.set(session.receipt, { settledAtMs: Date.now(), ...session })
    try {
      await invoke('record_playback_session', { session })
      return true
    } catch (e) {
      // 统计失败绝不能影响播放
      log.warn('record playback session failed:', e)
      return false
    } finally {
      unconfirmed.delete(session.receipt)
    }
  }

  /** 上报一段收听，入账后更新打开着的统计页 */
  async function sendLive(session: PlaybackSessionInput) {
    if (!await send(session)) return
    recorded.value++
    if (liveViews > 0) void refresh()
  }

  function toSession(snapshot: PlaybackStatsSnapshot<TrackedPlayback>): PlaybackSessionInput {
    return {
      // 后端 TrackInfo 是 snake_case 且 duration_ms/url 必填，
      // 直接传前端 camelCase TrackInfo 会反序列化失败被静默吞掉，
      // 必须走 toBackendTrack 转换（与 update_playlist_track 同一约定）
      track: toBackendTrack(snapshot.track.track),
      listenedMs: snapshot.listenedMs,
      playCountIncrement: snapshot.playCountIncrement,
      localPlaylistId: snapshot.track.localPlaylistId,
      receipt: `${receiptPrefix}-${++receiptSequence}`,
    }
  }

  async function submit(snapshot: PlaybackStatsSnapshot<TrackedPlayback> | null) {
    if (snapshot) await sendLive(toSession(snapshot))
  }

  function toTracked(track: TrackInfo | null): TrackedPlayback | null {
    if (!track || !track.id) return null
    return {
      // identityKey 只用于本地区分「是不是同一首」，真实身份键由后端派生
      identityKey: `${track.source}:${track.id}`,
      durationMs: track.durationMs || 0,
      track,
      localPlaylistId: usePlayerStore().localPlaylistIdFor(track),
    }
  }

  // 保存所有 watch stop 句柄与 listen unlisten，detach 时全部解除，
  // 避免 attach/detach 循环重复注册监听器并双计统计（MK-05）
  const watchStops: Array<() => void> = []
  const unlistens: Array<() => void> = []

  /// 接入播放器状态，全局只需调用一次
  function attach(restore?: TrayRestore) {
    if (attached) return
    attached = true
    const generation = ++attachGeneration
    const player = usePlayerStore()
    // 交叉淡化切歌时新歌还在加载，播放器却仍报告在播；没出声的这段不算收听（与平台听歌记录一致）
    const listening = () => player.isPlaying && !player.isLoadingAudio

    watchStops.push(watch(
      () => (player.currentTrack ? `${player.currentTrack.source}:${player.currentTrack.id}` : null),
      () => {
        void submit(tracker.onTrackChanged(toTracked(player.currentTrack)))
        // 换歌会停掉上一首的计时。交叉淡化和局域网房间换歌时播放态不变，下面的 watch 不会触发，
        // 这里不重新告知一次，新歌就整首都记 0 毫秒
        void submit(tracker.onPlayingChanged(listening()))
      },
      { immediate: true },
    ))

    watchStops.push(watch(
      listening,
      (playing) => void submit(tracker.onPlayingChanged(playing)),
      { immediate: true },
    ))

    // 旧页面把这几段标成了已结算，没等到确认就离开了；已经入账的由原生端按编号跳过
    for (const session of restore?.pageReload?.pendingStats ?? []) void sendLive(session)

    if (restore && player.loadedPlaybackTrackKey && player.loadedPlaybackTrackKey === restore.snapshot.playback.trackKey) {
      tracker.resumeFromTray(restore.snapshot.msUntilPlayCount, restore.elapsedMs)
    }

    // 位置回绕 = 单曲循环走完一轮，Android 同款判定
    watchStops.push(watch(
      () => player.positionMs,
      (position) => void submit(tracker.onProgress(position)),
    ))

    watchStops.push(watch(
      () => player.lastSeekCommand.seq,
      () => tracker.onManualSeek(player.positionMs),
    ))

    watchStops.push(watch(
      () => player.nativeTrackEndCount,
      () => void submit(tracker.onTrackEnded()),
      { flush: 'sync' },
    ))

    // 周期落盘：崩溃或强杀最多只丢一个窗口的收听时长
    flushTimer = setInterval(() => {
      if (!handedOffToTray && tracker.shouldFlushPeriodically()) {
        void submit(tracker.flushPeriodic())
      }
    }, PLAYBACK_STATS_PERIODIC_FLUSH_MS)

    void listen('playback-stats-changed', () => void refresh())
      .then(un => { if (attached && generation === attachGeneration) unlistens.push(un); else un() })
      .catch(error => log.warn('listen playback-stats-changed failed:', error))
  }

  function detach() {
    if (flushTimer) {
      clearInterval(flushTimer)
      flushTimer = null
    }
    watchStops.splice(0).forEach(stop => stop())
    unlistens.splice(0).forEach(un => un())
    attached = false
  }

  async function refresh() {
    // 并发刷新只采用最后一次请求的结果，较早发出的慢响应不能覆盖新数据
    const request = ++refreshSequence
    loading.value = true
    try {
      const overview = await invoke<StatsSummary[]>('get_playback_stats_overview')
      if (request !== refreshSequence) return
      const next = { ...summaries.value }
      for (const summary of overview) next[summary.period] = summary
      summaries.value = next
      loadError.value = null
    } catch (e) {
      if (request !== refreshSequence) return
      log.error('load playback stats failed:', e)
      loadError.value = String(e)
    } finally {
      if (request === refreshSequence) loading.value = false
    }
  }

  /** 把到此刻为止的收听入库，避免刚听的歌不计数 */
  async function settle() {
    const snapshot = tracker.flushPeriodic()
    if (snapshot) await send(toSession(snapshot))
  }

  /// 立刻结算当前收听并刷新，进统计页时调用
  async function flushAndRefresh() {
    await settle()
    await refresh()
  }

  /** 一首歌的累计统计，包含此刻正在听的这一段；没听过时为 null */
  async function trackTotal(track: TrackInfo): Promise<TrackStat | null> {
    await settle()
    return invoke<TrackStat | null>('get_track_playback_stat', { track: toBackendTrack(track) })
  }

  /** 一批歌的累计统计，顺序和传入的一致，没听过的为 null */
  async function trackPlays(tracks: readonly TrackInfo[]): Promise<(TrackPlays | null)[]> {
    await settle()
    return invoke<(TrackPlays | null)[]>('get_tracks_playback_plays', { tracks: tracks.map(toBackendTrack) })
  }

  /** 统计页打开期间保持数字最新，返回值在页面关闭时调用 */
  function watchLive(): () => void {
    liveViews++
    void flushAndRefresh()
    let stopped = false
    return () => {
      if (!stopped) liveViews--
      stopped = true
    }
  }

  /// 退出前结算，由 App 的关闭流程 await，比 beforeunload 里的 fire-and-forget 可靠
  async function flushFinal() {
    if (!handedOffToTray) await submit(tracker.flushFinal())
  }

  /**
   * 轻量模式释放页面：结算到此刻，之后的收听由原生端从同一时刻接着算。
   * saved 在入库后完成；页面没有被释放时调用 resumeAfterTrayHandOff
   */
  function handOffToTray() {
    const saved = submit(tracker.flushFinal())
    handedOffToTray = true
    const player = usePlayerStore()
    const current = player.isPlaying ? toTracked(player.currentTrack) : null
    return {
      saved,
      msUntilPlayCount: tracker.msUntilPlayCount(),
      session: current && { track: toBackendTrack(current.track), localPlaylistId: current.localPlaylistId },
    }
  }

  function resumeAfterTrayHandOff() {
    handedOffToTray = false
  }

  /** 页面刷新前结算之后取值，重建的页面接着算同一次播放，不会重复计次 */
  function msUntilPlayCount(): number | null {
    return tracker.msUntilPlayCount()
  }

  /** 已上报、还没确认入库的收听 */
  function unconfirmedSessions(): PlaybackSessionInput[] {
    return [...unconfirmed.values()]
  }

  async function clearAll() {
    await invoke('clear_playback_stats')
    await refresh()
  }

  async function removeTracks(identityKeys: string[]) {
    if (!identityKeys.length) return
    await invoke('remove_playback_stats', { identityKeys })
    await refresh()
  }

  return {
    summaries,
    current,
    activePeriod,
    loading,
    loadError,
    recorded,
    attach,
    detach,
    refresh,
    flushAndRefresh,
    trackTotal,
    trackPlays,
    watchLive,
    msUntilPlayCount,
    unconfirmedSessions,
    flushFinal,
    handOffToTray,
    resumeAfterTrayHandOff,
    clearAll,
    removeTracks,
  }
})
