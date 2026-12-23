// 听歌记录同步：把播放器状态转成平台收听记录（对齐 Android PlatformPlayHistoryReporter / PlatformPlayHistoryPolicy）
//
// 上报全部是尽力而为：失败只记日志不重试，不能反过来影响播放；
// 请求经单个队列串行发出，暂停心跳不会晚于“已看完”到达而把进度写回去；
// 每个平台各用一条计时线和一个代次：关闭平台或换号时代次加一，
// 之前的收听和排队的上报一律作废，重新开启或登录新账号后也不会补报。
// 每条计时线开始时向后端开一个会话，后端记下当时的账号：上报带着会话号，
// 会话作废或凭据已换成别的账号时后端不发送，前端撤不回的 IPC 也不会记到别的账号上
import { watch } from 'vue'
import type { TrackInfo } from '@/types/track'
import { biliSubtitleTarget } from '@/modules/lyrics/biliSubtitle'
import { resolveCommentTarget } from '@/modules/playback/commentTarget'
import { resolveBiliVideoSkipBvid, resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import { isServerTrack } from '@/modules/server/serverSong'
import { createLogger } from '@/utils/logger'
import { runPageWork } from '@/modules/persistence/pageWork'
import { summarizeLogError } from '@/utils/logSanitizer'
import { PlatformPlayReportTracker, type PlatformPlayReportEvent } from './platformPlayReportTracker'

const log = createLogger('playHistorySync')

const SCROBBLE_MIN_LISTEN_MS = 30_000
const BILI_TARGET_CACHE_SIZE = 32
const REPORT_QUEUE_CAPACITY = 64
const PLATFORMS = ['netease', 'bili', 'server'] as const

export type PlayHistorySyncFlags = Record<PlayHistoryPlatform, boolean>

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

/** 未登录由后端判定：开会话返回 null、B 站目标解析返回 null，都不会发请求 */
export interface PlatformPlayHistoryPort {
  /** 开始一段计时：后端记下此刻登录的账号并顶替该平台之前的会话；未登录时返回 null */
  beginSession(platform: PlayHistoryPlatform): Promise<number | null>
  /** 关闭同步：会话作废，后端放弃它派发后还没执行或没执行完的上报 */
  endSession(platform: PlayHistoryPlatform, session: number): Promise<unknown>
  scrobbleNetease(request: NeteaseScrobbleRequest, session: number): Promise<unknown>
  resolveBiliTarget(track: TrackInfo): Promise<BiliPlayHistoryTarget | null>
  reportBiliProgress(target: BiliPlayHistoryTarget, playedSec: number, session: number): Promise<unknown>
  /** 记到歌曲所属的那台服务器上；曲目 ID 自带配置编号，不会记到别的账号 */
  scrobbleServer(trackId: string, startedAtMs: number): Promise<unknown>
}

export type PlayHistoryPlatform = typeof PLATFORMS[number]
type Platform = PlayHistoryPlatform
type ReportEvent = PlatformPlayReportEvent<TrackInfo>

export type PlatformPlayHistoryTarget =
  | { platform: 'netease'; songId: number }
  | { platform: 'bili' }
  | { platform: 'server'; trackId: string }

/** 复用评论来源的平台判定：网易云歌曲即使音频回退到其他来源，也只记到网易云这首歌上 */
export function platformPlayHistoryTarget(track: TrackInfo): PlatformPlayHistoryTarget | null {
  if (isServerTrack(track)) return { platform: 'server', trackId: track.id }
  const source = resolveCommentTarget(track)
  if (source?.platform === 'netease') {
    const songId = Number(source.target)
    return Number.isSafeInteger(songId) && songId > 0 ? { platform: 'netease', songId } : null
  }
  return source?.platform === 'bilibili' ? { platform: 'bili' } : null
}

/**
 * 网易云和自建服务器只认一次像样的收听：至少听 30 秒；短歌播完且听过一半也算，
 * 来回切歌产生的几秒试听不上报，避免污染听歌排行
 */
export function shouldScrobble(event: ReportEvent): event is Extract<ReportEvent, { kind: 'finished' }> {
  if (event.kind !== 'finished') return false
  if (event.listenedMs >= SCROBBLE_MIN_LISTEN_MS) return true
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
  private song: TrackInfo | null = null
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
    this.song = song
    if (playing !== this.lastPlaying) events.push(...this.tracker.onPlayingChanged(playing))
    this.lastPlaying = playing
    this.started = true
    // 切歌时新歌会先和上一首的进度一起到达，这个进度不能作为新会话的回绕基准
    if (!songChanged) events.push(...this.tracker.onProgress(positionMs))
    return events
  }

  listenedMs(): number {
    return this.tracker.listenedSoFar()
  }

  /** 当前歌曲所属平台；只有这个平台的计时线会上报它 */
  songPlatform(): Platform | null {
    return this.song && (platformPlayHistoryTarget(this.song)?.platform ?? null)
  }

  sinceStartMs(): number {
    return this.tracker.sinceStart()
  }

  resume(listenedMs: number, sinceStartMs: number): void {
    this.tracker.addListened(listenedMs, sinceStartMs)
  }
}

export interface PlatformPlayHistoryReporterOptions {
  port: PlatformPlayHistoryPort
  songKey: (track: TrackInfo) => string
  newTracker?: () => PlatformPlayReportTracker<TrackInfo>
  /** 系统时间，服务器按它记录收听的开始时刻 */
  now?: () => number
}

type SessionId = Promise<number | null>

interface ReportJob {
  platform: Platform
  generation: number
  /** 派发时所在计时线的会话；为 null 表示未登录，不发送 */
  session: SessionId
  /** isCurrent 在等待网络之后复核：期间平台被关闭或换号就不再发送 */
  run: (isCurrent: () => boolean, session: SessionId) => Promise<void>
}

const NO_SESSION: SessionId = Promise.resolve(null)
const ALL_OFF: PlayHistorySyncFlags = { netease: false, bili: false, server: false }

export class PlatformPlayHistoryReporter {
  private flags: PlayHistorySyncFlags = { ...ALL_OFF }
  private readonly lanes: Record<Platform, Lane>
  private readonly generations: Record<Platform, number> = { netease: 0, bili: 0, server: 0 }
  private readonly sessions: Record<Platform, SessionId | null> = { netease: null, bili: null, server: null }
  private queue: ReportJob[] = []
  private draining = false
  private drained: Promise<void> = Promise.resolve()
  private closed = false
  // Map 按插入顺序迭代，命中时删除再插入即可当 LRU 用
  private readonly biliTargets = new Map<string, BiliPlayHistoryTarget>()
  private readonly port: PlatformPlayHistoryPort
  private readonly songKey: (track: TrackInfo) => string
  private readonly newTracker: () => PlatformPlayReportTracker<TrackInfo>
  private readonly now: () => number

  constructor(options: PlatformPlayHistoryReporterOptions) {
    this.now = options.now ?? Date.now
    this.port = options.port
    this.songKey = options.songKey
    this.newTracker = options.newTracker
      ?? (() => new PlatformPlayReportTracker<TrackInfo>({ songKey: this.songKey, durationMs: track => track.durationMs || 0 }))
    this.lanes = { netease: this.newLane(), bili: this.newLane(), server: this.newLane() }
  }

  /**
   * 平台开启时重建计时线，开启前已经听过的时长不计入；
   * 关闭时作废它排队和在途的上报，重新开启也不会把关闭前的收听补发出去
   */
  updateFlags(next: PlayHistorySyncFlags): void {
    for (const platform of PLATFORMS) {
      if (next[platform] === this.flags[platform]) continue
      this.restart(platform, next[platform])
    }
    this.flags = { ...next }
  }

  /** 平台账号变化（登录、登出、换号）：之前的收听和排队的上报都不能记到当前账号上 */
  resetAccount(platform: Platform): void {
    if (!this.closed) this.restart(platform, this.flags[platform])
  }

  onPlayerState(song: TrackInfo | null, playing: boolean, positionMs: number): void {
    if (this.closed) return
    const netease = this.flags.netease ? this.lanes.netease.feed(song, playing, positionMs) : []
    const bili = this.flags.bili ? this.lanes.bili.feed(song, playing, positionMs) : []
    const server = this.flags.server ? this.lanes.server.feed(song, playing, positionMs) : []
    // 每条计时线只处理自己平台的歌曲，几个平台都开启时同一首歌不会重复上报
    netease.forEach(event => this.dispatchNetease(event))
    bili.forEach(event => this.dispatchBili(event))
    server.forEach(event => this.dispatchServer(event))
  }

  /**
   * 轻量模式释放页面前交给原生端暂存。只读当前歌曲所属平台的计时线：
   * 各平台开启的时刻可能不同，别的计时线的时长不能算到它头上
   */
  listenedMs(): number | null {
    const platform = this.reportingPlatform()
    return platform ? this.lanes[platform].listenedMs() : null
  }

  /** 当前这首开始收听的时刻（Unix 毫秒），与 listenedMs 一起暂存：中途暂停过就不能由时长倒推 */
  startedAtMs(): number | null {
    const platform = this.reportingPlatform()
    return platform ? this.now() - this.lanes[platform].sinceStartMs() : null
  }

  /** 页面重建后接回当前这首在释放前和释放期间的收听，曲终时照常判断是否上报 */
  resumeListening(listenedMs: number, startedAtMs?: number | null): void {
    const platform = this.reportingPlatform()
    if (platform) this.lanes[platform].resume(listenedMs, startedAtMs ? this.now() - startedAtMs : 0)
  }

  private reportingPlatform(): Platform | null {
    if (this.closed) return null
    return PLATFORMS.find(platform => this.flags[platform] && this.lanes[platform].songPlatform() === platform) ?? null
  }

  /** 开关全部关闭时调用：正在等待的请求和排队中的请求都直接放弃（对齐 Android 取消消费者协程） */
  close(): void {
    this.updateFlags(ALL_OFF)
    this.closed = true
    this.queue = []
  }

  /** 队列发完后完成，供测试等待 */
  idle(): Promise<void> {
    return this.drained
  }

  private newLane(): Lane {
    return new Lane(this.songKey, this.newTracker)
  }

  private restart(platform: Platform, enabled: boolean): void {
    this.generations[platform]++
    this.lanes[platform] = this.newLane()
    this.queue = this.queue.filter(job => job.platform !== platform)
    // 已经发出的 IPC 前端撤不回：旧会话作废后后端不再执行它，新会话在后端顶替旧会话
    this.endSession(platform)
    if (enabled) {
      this.sessions[platform] = this.port.beginSession(platform).catch(error => {
        log.warn(`${platform} play history session failed: ${summarizeLogError(error)}`)
        return null
      })
    }
  }

  private endSession(platform: Platform): void {
    const previous = this.sessions[platform]
    this.sessions[platform] = null
    void previous?.then(session => (session === null ? undefined : this.port.endSession(platform, session)))
      .catch(error => log.warn(`${platform} play history session end failed: ${summarizeLogError(error)}`))
  }

  /** 会话开好、且等待期间没有关闭或换号时返回会话号 */
  private async openSession(session: SessionId, isCurrent: () => boolean): Promise<number | null> {
    const id = await session
    return id !== null && isCurrent() ? id : null
  }

  private isCurrent(job: ReportJob): boolean {
    return !this.closed && this.flags[job.platform] && this.generations[job.platform] === job.generation
  }

  private dispatchNetease(event: ReportEvent): void {
    const target = platformPlayHistoryTarget(event.song)
    if (target?.platform !== 'netease' || !shouldScrobble(event)) return
    const request: NeteaseScrobbleRequest = {
      songId: target.songId,
      listenedSec: Math.floor(event.listenedMs / 1000),
      durationSec: Math.floor(Math.max(0, event.song.durationMs || 0) / 1000),
      completed: event.completed,
    }
    this.report('netease', async (isCurrent, session) => {
      const id = await this.openSession(session, isCurrent)
      if (id !== null) await this.port.scrobbleNetease(request, id)
    })
  }

  private dispatchServer(event: ReportEvent): void {
    const target = platformPlayHistoryTarget(event.song)
    if (target?.platform !== 'server' || !shouldScrobble(event)) return
    // 服务器的播放记录按开始时间排，报上去的是开始收听的时刻，不是现在
    const startedAtMs = Math.round(this.now() - event.sinceStartMs)
    this.report('server', async (isCurrent, session) => {
      const id = await this.openSession(session, isCurrent)
      if (id !== null) await this.port.scrobbleServer(target.trackId, startedAtMs)
    })
  }

  private dispatchBili(event: ReportEvent): void {
    if (platformPlayHistoryTarget(event.song)?.platform !== 'bili') return
    this.report('bili', (isCurrent, session) => this.reportBili(event, isCurrent, session))
  }

  private async reportBili(event: ReportEvent, isCurrent: () => boolean, session: SessionId): Promise<void> {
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
    // 目标解析可能要等网络，期间用户关闭了 B 站同步或换了账号就不再发送
    const id = await this.openSession(session, isCurrent)
    if (id !== null) await this.port.reportBiliProgress(target, biliPlayedSeconds(event), id)
  }

  private report(platform: Platform, run: ReportJob['run']): void {
    if (this.closed) return
    this.queue.push({ platform, generation: this.generations[platform], session: this.sessions[platform] ?? NO_SESSION, run })
    // 积压时丢掉最旧的一条，与 Android 的 DROP_OLDEST 队列一致
    if (this.queue.length > REPORT_QUEUE_CAPACITY) this.queue.shift()
    if (!this.draining) this.drained = runPageWork(() => this.drain())
  }

  // 标记在循环退出的同一步清掉：等待中的微任务里再入队也一定会被接着发出
  private async drain(): Promise<void> {
    this.draining = true
    try {
      for (let job = this.queue.shift(); job && !this.closed; job = this.queue.shift()) {
        // 关闭或换号会把排队的任务移出队列，这里再按代次确认一次
        const current = job
        if (!this.isCurrent(current)) continue
        try {
          await current.run(() => this.isCurrent(current), current.session)
        } catch (error) {
          log.warn(`${current.platform} play history report failed: ${summarizeLogError(error)}`)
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
  /** 订阅平台账号变化，返回取消订阅 */
  accountChanges?: (listener: (platform: PlayHistoryPlatform) => void) => () => void
  /** 订阅自然播完，参数是引擎停下的位置；要在切到下一首之前同步通知。返回取消订阅 */
  trackEnds?: (listener: (positionMs: number) => void) => () => void
}

/**
 * 以观察者身份订阅播放状态；开关全部关闭时不跟踪播放状态，也不产生任何请求。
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
  const stopAccounts = sources.accountChanges?.(platform => {
    if (!reporter) return
    reporter.resetAccount(platform)
    // 新账号从当前这一刻开始计时
    feed()
  })
  // 曲终前最后一段进度可能没送到：轻量模式重建页面期间播完时，页面停在重建那一刻的进度上
  const stopEnds = sources.trackEnds?.(positionMs => {
    const state = sources.player()
    reporter?.onPlayerState(state.track, state.playing, positionMs)
  })
  const stopFlags = watch(
    () => PLATFORMS.map(platform => sources.flags()[platform]),
    () => {
      const flags = sources.flags()
      if (!PLATFORMS.some(platform => flags[platform])) {
        stopActive()
        return
      }
      reporter ??= createReporter()
      reporter.updateFlags(flags)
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
    stopAccounts?.()
    stopEnds?.()
    stopFlags()
    stopActive()
  }
}
