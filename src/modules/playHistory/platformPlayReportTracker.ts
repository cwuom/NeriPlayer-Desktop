// 收听上报计时器：逐条移植 Android PlatformPlayReportTracker
//
// 只依赖当前歌曲、播放状态和进度三个输入，以观察者身份运行，不侵入播放核心；
// listenedMs 只统计真实播放时长，拖动进度和暂停都不计入；单曲循环通过进度回绕识别为新的一次收听

export const PLATFORM_PLAY_REPORT_HEARTBEAT_MS = 15_000
const END_TOLERANCE_MS = 3_000
const POSITION_WRAP_TOLERANCE_MS = 3_000
// 一段内墙钟比进度多走这么多就视为系统睡眠：WebView 的 performance.now 睡眠期间照走，播放状态却没变
const CLOCK_JUMP_TOLERANCE_MS = 30_000

export interface PlatformPlayHeartbeat<T> {
  kind: 'heartbeat'
  song: T
  positionMs: number
  listenedMs: number
}

export interface PlatformPlayFinished<T> {
  kind: 'finished'
  song: T
  positionMs: number
  listenedMs: number
  /** 从这次收听开始到现在经过的时间，含暂停；用来推算开始时刻 */
  sinceStartMs: number
  completed: boolean
}

export type PlatformPlayReportEvent<T> = PlatformPlayHeartbeat<T> | PlatformPlayFinished<T>

export interface PlatformPlayReportTrackerOptions<T> {
  songKey: (song: T) => string
  durationMs: (song: T) => number
  heartbeatIntervalMs?: number
  now?: () => number
}

/** 上一次接近结尾、这一次接近开头才算回绕（对齐 Android hasPlaybackPositionWrapped） */
function hasPositionWrapped(previousMs: number | null, positionMs: number, durationMs: number): boolean {
  if (durationMs <= 0 || previousMs === null || previousMs <= positionMs) return false
  return previousMs >= Math.max(0, durationMs - POSITION_WRAP_TOLERANCE_MS) && positionMs <= POSITION_WRAP_TOLERANCE_MS
}

export class PlatformPlayReportTracker<T> {
  private song: T | null = null
  private trackedKey: string | null = null
  private playing = false
  private segmentStartMs: number | null = null
  private segmentStartPositionMs: number | null = null
  private sessionStartMs: number | null = null
  private listenedMs = 0
  private listenedAtLastHeartbeatMs = 0
  private lastPositionMs: number | null = null
  private readonly songKey: (song: T) => string
  private readonly durationOf: (song: T) => number
  private readonly heartbeatIntervalMs: number
  private readonly now: () => number

  constructor(options: PlatformPlayReportTrackerOptions<T>) {
    this.songKey = options.songKey
    this.durationOf = options.durationMs
    this.heartbeatIntervalMs = options.heartbeatIntervalMs ?? PLATFORM_PLAY_REPORT_HEARTBEAT_MS
    this.now = options.now ?? (() => performance.now())
  }

  onSongChanged(newSong: T | null): PlatformPlayReportEvent<T>[] {
    const newKey = newSong === null ? null : this.songKey(newSong)
    if (newKey === this.trackedKey) {
      if (newSong !== null) this.song = newSong
      return []
    }
    const events = present(this.finishSession(this.isNearEnd()))
    this.song = newSong
    this.trackedKey = newKey
    this.resetSession()
    return events
  }

  onPlayingChanged(isPlaying: boolean): PlatformPlayReportEvent<T>[] {
    if (isPlaying === this.playing) return []
    this.playing = isPlaying
    if (isPlaying) {
      this.startSegment()
      return []
    }
    this.collectSegment()
    this.segmentStartMs = null
    // 队列最后一首播完时不会切歌，停在片尾就直接结算，避免记录一直悬着
    if (this.isNearEnd()) {
      const finished = this.finishSession(true)
      this.resetSession()
      return present(finished)
    }
    // 暂停时补一次心跳，让平台记录到暂停位置
    return present(this.heartbeat())
  }

  onProgress(positionMs: number): PlatformPlayReportEvent<T>[] {
    const current = this.song
    if (current === null) return []
    const resolved = Math.max(0, positionMs)
    const previous = this.lastPositionMs
    this.lastPositionMs = resolved
    if (hasPositionWrapped(previous, resolved, this.durationOf(current)) && this.hasHeardMostOf(current)) {
      const finished = this.finishSession(true, previous ?? resolved)
      this.resetSession()
      this.lastPositionMs = resolved
      this.startSegment()
      return present(finished)
    }
    if (!this.playing) return []
    this.collectSegment()
    this.startSegment()
    if (this.listenedMs - this.listenedAtLastHeartbeatMs < this.heartbeatIntervalMs) return []
    return present(this.heartbeat())
  }

  /** 当前这首已累计的收听时长，含正在进行的一段 */
  listenedSoFar(): number {
    this.collectSegment()
    this.startSegment()
    return this.listenedMs
  }

  /** 从这次收听开始到现在经过的时间，含暂停；还没开始听时为 0 */
  sinceStart(): number {
    return this.sessionStartMs === null ? 0 : this.now() - this.sessionStartMs
  }

  /**
   * 轻量模式重建页面后，补上释放前与释放期间这首歌的收听。
   * `sinceStartMs` 是这次收听开始到现在经过的时间；只知道时长时按中间没有暂停推算
   */
  addListened(ms: number, sinceStartMs = 0): void {
    if (this.song === null || ms <= 0) return
    this.listenedMs += ms
    this.sessionStartMs = Math.min((this.sessionStartMs ?? this.now()) - ms, this.now() - sinceStartMs)
  }

  // 只有真正听过大半首才算单曲循环，切歌时残留的上一首进度不会被当成播完
  private hasHeardMostOf(current: T): boolean {
    this.collectSegment()
    this.startSegment()
    return this.listenedMs * 2 >= this.durationOf(current)
  }

  private heartbeat(): PlatformPlayHeartbeat<T> | null {
    // 累计时长只增不减，没有新增收听就不重复上报同一个位置
    if (this.song === null || this.listenedMs <= this.listenedAtLastHeartbeatMs) return null
    this.listenedAtLastHeartbeatMs = this.listenedMs
    return { kind: 'heartbeat', song: this.song, positionMs: this.lastPositionMs ?? 0, listenedMs: this.listenedMs }
  }

  private finishSession(completed: boolean, positionMs = this.lastPositionMs): PlatformPlayFinished<T> | null {
    this.collectSegment()
    if (this.song === null || this.listenedMs <= 0) return null
    const sinceStartMs = Math.max(this.listenedMs, this.sinceStart())
    return { kind: 'finished', song: this.song, positionMs: positionMs ?? 0, listenedMs: this.listenedMs, sinceStartMs, completed }
  }

  private resetSession(): void {
    this.sessionStartMs = null
    this.listenedMs = 0
    this.listenedAtLastHeartbeatMs = 0
    this.lastPositionMs = null
    this.segmentStartMs = null
    if (this.playing) this.startSegment()
  }

  private startSegment(): void {
    if (this.song === null || !this.playing || this.segmentStartMs !== null) return
    this.segmentStartMs = this.now()
    this.sessionStartMs ??= this.segmentStartMs
    this.segmentStartPositionMs = this.lastPositionMs
  }

  private collectSegment(): void {
    const start = this.segmentStartMs
    if (start === null) return
    this.segmentStartMs = null
    // 一个进度都没收到就没有在播的证据（可能一直卡在缓冲），这段等待不算收听，也不算已经开始
    if (this.lastPositionMs === null) {
      if (this.listenedMs === 0) this.sessionStartMs = null
      return
    }
    const elapsed = this.now() - start
    // 会话第一段没有起点进度，按从 0 开始估算推进量的上限，首个进度到达前空等的时间同样不算
    const startPosition = this.segmentStartPositionMs ?? 0
    const advanced = Math.max(0, this.lastPositionMs - startPosition)
    // 唤醒后这一段只按进度实际推进的时长计，睡着的那段不算收听
    const listened = elapsed - advanced > CLOCK_JUMP_TOLERANCE_MS ? advanced : elapsed
    if (listened > 0) this.listenedMs += listened
  }

  private isNearEnd(): boolean {
    if (this.song === null || this.lastPositionMs === null) return false
    const durationMs = this.durationOf(this.song)
    return durationMs > 0 && this.lastPositionMs >= durationMs - END_TOLERANCE_MS
  }
}

function present<E>(event: E | null): E[] {
  return event === null ? [] : [event]
}
