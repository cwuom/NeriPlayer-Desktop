// 听歌记录同步：把播放器状态转成平台收听记录（对齐 Android PlatformPlayHistoryReporter / PlatformPlayHistoryPolicy）
//
// 上报全部是尽力而为：失败只记日志不重试，不能反过来影响播放；
// 请求经单个队列串行发出，暂停心跳不会晚于“已看完”到达而把进度写回去；
// 每个平台各用一条计时线，某个平台关闭期间的收听不会在它开启后补报
import { watch } from 'vue'
import type { TrackInfo } from '@/types/track'
import { biliSubtitleTarget } from '@/modules/lyrics/biliSubtitle'
import { resolveCommentTarget } from '@/modules/playback/commentTarget'
import { resolveBiliVideoSkipBvid, resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import { PlatformPlayReportTracker, type PlatformPlayReportEvent } from './platformPlayReportTracker'

const log = createLogger('playHistorySync')

const NETEASE_SCROBBLE_MIN_LISTEN_MS = 30_000
const BILI_TARGET_CACHE_SIZE = 32
const REPORT_QUEUE_CAPACITY = 64

export interface PlayHistorySyncFlags {
  netease: boolean
  bili: boolean
}

/** 观看历史按 aid + cid 记到具体分 P 上；有 bvid 时优先用 bvid */
export interface BiliPlayHistoryTarget {
  aid: number | null
  bvid: string | null
  cid: number
}

export interface NeteaseScrobbleRequest {
  songId: number
  listenedSec: number
  durationSec: number
  completed: boolean
}

/** 未登录由后端判定：网易云返回 false、B 站目标解析返回 null，都不会发请求 */
export interface PlatformPlayHistoryPort {
  scrobbleNetease(request: NeteaseScrobbleRequest): Promise<unknown>
  resolveBiliTarget(track: TrackInfo): Promise<BiliPlayHistoryTarget | null>
  reportBiliProgress(target: BiliPlayHistoryTarget, playedSec: number): Promise<unknown>
  /** 让后端放弃已经发出、还没完成的上报，剩下的上传不再发出 */
  cancelInFlight(): Promise<unknown>
}

type Platform = 'netease' | 'bili'
type ReportEvent = PlatformPlayReportEvent<TrackInfo>

export type PlatformPlayHistoryTarget = { platform: 'netease'; songId: number } | { platform: 'bili' }

/** 复用评论来源的平台判定：网易云歌曲即使音频回退到其他来源，也只记到网易云这首歌上 */
export function platformPlayHistoryTarget(track: TrackInfo): PlatformPlayHistoryTarget | null {
  const source = resolveCommentTarget(track)
  if (source?.platform === 'netease') {
    const songId = Number(source.target)
    return Number.isSafeInteger(songId) && songId > 0 ? { platform: 'netease', songId } : null
  }
  return source?.platform === 'bilibili' ? { platform: 'bili' } : null
}

/**
 * 网易云只认一次像样的收听：至少听 30 秒；短歌播完且听过一半也算，
 * 来回切歌产生的几秒试听不上报，避免污染听歌排行
 */
export function shouldScrobbleNetease(event: ReportEvent): boolean {
  if (event.kind !== 'finished') return false
  if (event.listenedMs >= NETEASE_SCROBBLE_MIN_LISTEN_MS) return true
  const durationMs = event.song.durationMs
  return event.completed && durationMs > 0 && event.listenedMs * 2 >= durationMs
}

/** 播放完毕按 B 站约定上报 -1，下次打开视频不会停在片尾 */
export function biliPlayedSeconds(event: ReportEvent): number {
  return event.kind === 'finished' && event.completed ? -1 : Math.floor(event.positionMs / 1000)
}

function positiveInteger(value: unknown): number | null {
  const number = typeof value === 'number' ? value
    : typeof value === 'string' && /^\d+$/.test(value.trim()) ? Number(value.trim()) : Number.NaN
  return Number.isSafeInteger(number) && number > 0 ? number : null
}

/**
 * 同步过来的歌曲同时保存了 aid 与 cid，可以直接上报；
 * 其他歌曲的 id 可能是旧版打包键，交给播放侧同一套解析，避免把历史记到别的视频上
 */
export function directBiliPlayHistoryTarget(track: TrackInfo): BiliPlayHistoryTarget | null {
  const aid = positiveInteger(track.syncPayload?.audioId ?? track.syncPayload?.audio_id)
  const cid = resolveBiliVideoSkipCid(track)
  if (aid === null || cid === null) return null
  return { aid, cid, bvid: resolveBiliVideoSkipBvid(track) }
}

export interface BiliPlaybackIds {
  bvid: string
  avid: number | null
  cid: number | null
}

/** 能直接确定的不发请求，其余按播放时的视频 / 分 P 标识交给后端解析 */
export async function resolveBiliPlayHistoryTarget(
  track: TrackInfo,
  resolveRemote: (ids: BiliPlaybackIds) => Promise<BiliPlayHistoryTarget | null>,
): Promise<BiliPlayHistoryTarget | null> {
  const direct = directBiliPlayHistoryTarget(track)
  if (direct) return direct
  const ids = biliSubtitleTarget(track)
  return ids ? resolveRemote(ids) : null
}

class Lane {
  private readonly tracker: PlatformPlayReportTracker<TrackInfo>
  private lastSongKey: string | null = null
  private lastPlaying = false
  private started = false

  constructor(private readonly songKey: (track: TrackInfo) => string, newTracker: () => PlatformPlayReportTracker<TrackInfo>) {
    this.tracker = newTracker()
  }

  feed(song: TrackInfo | null, playing: boolean, positionMs: number): ReportEvent[] {
    const events: ReportEvent[] = []
    const key = song === null ? null : this.songKey(song)
    // 元数据刷新会换成新对象，按身份判断是否真的切歌
    const songChanged = !this.started || key !== this.lastSongKey
    events.push(...this.tracker.onSongChanged(song))
    this.lastSongKey = key
    if (playing !== this.lastPlaying) events.push(...this.tracker.onPlayingChanged(playing))
    this.lastPlaying = playing
    this.started = true
    // 切歌时新歌会先和上一首的进度一起到达，这个进度不能作为新会话的回绕基准
    if (!songChanged) events.push(...this.tracker.onProgress(positionMs))
    return events
  }
}

export interface PlatformPlayHistoryReporterOptions {
  port: PlatformPlayHistoryPort
  songKey: (track: TrackInfo) => string
  newTracker?: () => PlatformPlayReportTracker<TrackInfo>
}

export class PlatformPlayHistoryReporter {
  private flags: PlayHistorySyncFlags = { netease: false, bili: false }
  private neteaseLane: Lane
  private biliLane: Lane
  private readonly queue: Array<{ platform: Platform; run: () => Promise<void> }> = []
  private draining = false
  private drained: Promise<void> = Promise.resolve()
  private closed = false
  // Map 按插入顺序迭代，命中时删除再插入即可当 LRU 用
  private readonly biliTargets = new Map<string, BiliPlayHistoryTarget>()
  private readonly port: PlatformPlayHistoryPort
  private readonly songKey: (track: TrackInfo) => string
  private readonly newTracker: () => PlatformPlayReportTracker<TrackInfo>

  constructor(options: PlatformPlayHistoryReporterOptions) {
    this.port = options.port
    this.songKey = options.songKey
    this.newTracker = options.newTracker
      ?? (() => new PlatformPlayReportTracker<TrackInfo>({ songKey: this.songKey, durationMs: track => track.durationMs || 0 }))
    this.neteaseLane = this.newLane()
    this.biliLane = this.newLane()
  }

  /** 平台从关闭切到开启时重建它的计时线，开启前已经听过的时长不计入 */
  updateFlags(next: PlayHistorySyncFlags): void {
    if (next.netease && !this.flags.netease) this.neteaseLane = this.newLane()
    if (next.bili && !this.flags.bili) this.biliLane = this.newLane()
    this.flags = { ...next }
  }

  onPlayerState(song: TrackInfo | null, playing: boolean, positionMs: number): void {
    if (this.closed) return
    const netease = this.flags.netease ? this.neteaseLane.feed(song, playing, positionMs) : []
    const bili = this.flags.bili ? this.biliLane.feed(song, playing, positionMs) : []
    // 每条计时线只处理自己平台的歌曲，两个平台都开启时同一首歌不会重复上报
    netease.forEach(event => this.dispatchNetease(event))
    bili.forEach(event => this.dispatchBili(event))
  }

  /** 开关全部关闭时调用：正在等待的请求和排队中的请求都直接放弃（对齐 Android 取消消费者协程） */
  close(): void {
    const inFlight = this.draining
    this.updateFlags({ netease: false, bili: false })
    this.closed = true
    this.queue.length = 0
    // 已经发出的 IPC 前端撤不回，交给后端中止
    if (inFlight) {
      void this.port.cancelInFlight().catch(error => log.warn(`play history cancellation failed: ${summarizeLogError(error)}`))
    }
  }

  /** 队列发完后完成，供测试等待 */
  idle(): Promise<void> {
    return this.drained
  }

  private newLane(): Lane {
    return new Lane(this.songKey, this.newTracker)
  }

  private dispatchNetease(event: ReportEvent): void {
    const target = platformPlayHistoryTarget(event.song)
    if (target?.platform !== 'netease' || !shouldScrobbleNetease(event)) return
    const request: NeteaseScrobbleRequest = {
      songId: target.songId,
      listenedSec: Math.floor(event.listenedMs / 1000),
      durationSec: Math.floor(Math.max(0, event.song.durationMs || 0) / 1000),
      completed: event.kind === 'finished' && event.completed,
    }
    this.report('netease', async () => { await this.port.scrobbleNetease(request) })
  }

  private dispatchBili(event: ReportEvent): void {
    if (platformPlayHistoryTarget(event.song)?.platform !== 'bili') return
    this.report('bili', () => this.reportBili(event))
  }

  private async reportBili(event: ReportEvent): Promise<void> {
    const key = this.songKey(event.song)
    let target = this.biliTargets.get(key) ?? null
    if (target) {
      this.biliTargets.delete(key)
    } else {
      target = await this.port.resolveBiliTarget(event.song)
      if (!target) return
    }
    this.biliTargets.set(key, target)
    while (this.biliTargets.size > BILI_TARGET_CACHE_SIZE) this.biliTargets.delete(this.biliTargets.keys().next().value!)
    // 目标解析可能要等网络，期间用户关闭了 B 站同步就不再发送
    if (this.closed || !this.flags.bili) return
    await this.port.reportBiliProgress(target, biliPlayedSeconds(event))
  }

  private report(platform: Platform, run: () => Promise<void>): void {
    if (this.closed) return
    this.queue.push({ platform, run })
    // 积压时丢掉最旧的一条，与 Android 的 DROP_OLDEST 队列一致
    if (this.queue.length > REPORT_QUEUE_CAPACITY) this.queue.shift()
    if (!this.draining) this.drained = this.drain()
  }

  // 标记在循环退出的同一步清掉：等待中的微任务里再入队也一定会被接着发出
  private async drain(): Promise<void> {
    this.draining = true
    try {
      for (let job = this.queue.shift(); job && !this.closed; job = this.queue.shift()) {
        // 排队期间用户可能已经关闭该平台，发送前按当前开关再确认一次
        if (!this.flags[job.platform]) continue
        try {
          await job.run()
        } catch (error) {
          log.warn(`${job.platform} play history report failed: ${summarizeLogError(error)}`)
        }
      }
    } finally {
      this.draining = false
    }
  }
}

export interface PlayHistoryPlayerState {
  track: TrackInfo | null
  playing: boolean
  positionMs: number
}

export interface PlayHistorySyncSources {
  flags: () => PlayHistorySyncFlags
  player: () => PlayHistoryPlayerState
}

/**
 * 以观察者身份订阅播放状态；两个开关都关闭时不跟踪播放状态，也不产生任何请求。
 * 返回值停止订阅并放弃还没发出的上报
 */
export function watchPlatformPlayHistory(
  sources: PlayHistorySyncSources,
  createReporter: () => PlatformPlayHistoryReporter,
): () => void {
  let reporter: PlatformPlayHistoryReporter | null = null
  let stopPlayer: (() => void) | null = null
  const feed = () => {
    const state = sources.player()
    reporter?.onPlayerState(state.track, state.playing, state.positionMs)
  }
  const stopActive = () => {
    stopPlayer?.()
    stopPlayer = null
    reporter?.close()
    reporter = null
  }
  const stopFlags = watch(
    () => [sources.flags().netease, sources.flags().bili] as const,
    ([netease, bili]) => {
      if (!netease && !bili) {
        stopActive()
        return
      }
      reporter ??= createReporter()
      reporter.updateFlags({ netease, bili })
      // 刚开启的平台立即拿到当前播放状态，与 Android 切换开关后重新订阅一致
      feed()
      stopPlayer ??= watch(() => {
        const state = sources.player()
        return [state.track, state.playing, state.positionMs] as const
      }, feed)
    },
    { immediate: true },
  )
  return () => {
    stopFlags()
    stopActive()
  }
}
