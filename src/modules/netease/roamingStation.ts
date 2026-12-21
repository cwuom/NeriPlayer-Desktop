// 私人漫游电台：选定一个模式后持续播放，队列快见底时自动补歌（对齐 Android NeteaseRoamingStation）。
//
// 电台不接管播放器，只往普通队列里放歌并盯着队列：用户换了别的歌单播放，队列里就不再以电台的歌为主，
// 电台随即自己停下，不会往别人的队列里塞歌。取歌要走网络，回来时队列或账号可能已经换了，
// 所以每次往播放器写之前都要核对队列还是发请求时的那个、账号也没变，否则这批歌作废
import type { TrackInfo } from '@/types/track'
import type { RoamingMode } from './roamingModes'

/** 当前歌后面只剩这么多首时补下一批 */
export const ROAMING_REFILL_THRESHOLD = 2
/** 凑一批歌最多请求几次：接口一次最多回 3 首，还可能和已有的重复 */
export const ROAMING_MAX_FETCH_ROUNDS = 4
/** 局域网房间里换队列要等主控确认，超过这个时间就当作没换上 */
export const ROAMING_HANDOFF_TIMEOUT_MS = 10_000

/** 电台对播放器的全部依赖，便于在测试里替换 */
export interface RoamingPlayerPort {
  /** 当前队列的歌曲 id，按队列原顺序 */
  queueIds: () => string[]
  currentId: () => string | null
  /** 按实际播放顺序，当前歌后面还剩几首；当前歌不在队列里时为 null */
  remaining: () => number | null
  /** 当前网易云账号的标识，退出或换号后会变；未登录为 null */
  accountKey: () => string | null
  play: (songs: TrackInfo[]) => void
  append: (songs: TrackInfo[]) => void
  /** 心动模式会往当前歌后面插自己的歌，和电台抢同一个队列；电台的歌真的进了队列才关 */
  turnOffHeartbeat: () => void
}

/** mode 为 null 表示电台没在播；starting 只在开播取第一批歌期间为 true */
export interface RoamingState {
  mode: RoamingMode | null
  starting: boolean
}

/** 页面释放、重新加载前后要带过去的场景 */
export interface RoamingSession {
  modeId: string
  songIds: string[]
}

export type RoamingFailure = 'start_failed' | 'empty' | 'not_played'

export interface RoamingCallbacks {
  fetchBatch: (mode: RoamingMode) => Promise<TrackInfo[]>
  onState: (state: RoamingState) => void
  onFailure: (failure: RoamingFailure, error: unknown) => void
}

/** 一次选定的场景，连同它放进队列的歌 */
interface Session {
  mode: RoamingMode
  account: string | null
  /** 用来判断队列是否还归这个场景、以及给新一批去重 */
  songIds: Set<string>
}

type OpenResult =
  | { kind: 'opened' }
  /** 用户在这期间改播别的，或者换了账号 */
  | { kind: 'superseded' }
  | { kind: 'failed'; failure: RoamingFailure; error?: unknown }

const IDLE: RoamingState = { mode: null, starting: false }

function sameIds(first: readonly string[], second: readonly string[]): boolean {
  return first.length === second.length && first.every((id, index) => id === second[index])
}

export class RoamingStation {
  /** 歌已经进了队列、正在补歌的场景；新场景真正开播之前一直是旧的那个 */
  private playing: Session | null = null
  /** 每次开播、结束 +1，作废上一轮还在途的请求 */
  private run = 0
  private starting = false
  private refilling = false
  /** 补歌失败后同一首歌上不再重试，等切到下一首再试，免得弱网下连续打接口 */
  private refillBlockedAt: string | null = null
  private handoffWaiter: (() => void) | null = null

  constructor(
    private readonly port: RoamingPlayerPort,
    private readonly callbacks: RoamingCallbacks,
  ) {}

  async start(mode: RoamingMode): Promise<void> {
    const run = this.beginRun()
    const previous = this.playing
    const next: Session = { mode, account: this.port.accountKey(), songIds: new Set() }
    this.starting = true
    this.callbacks.onState({ mode, starting: true })
    const result = await this.open(next, run)
    if (run !== this.run) return
    this.starting = false
    // 新场景没开起来时，旧场景的歌多半还在放，接着给它补歌，别让它放完就停
    const current = result.kind === 'opened' ? next : previous && this.isStillPlaying(previous) ? previous : null
    this.playing = current
    this.callbacks.onState({ mode: current?.mode ?? null, starting: false })
    if (result.kind === 'failed') this.callbacks.onFailure(result.failure, result.error)
    this.check()
  }

  stop(): void {
    this.beginRun()
    this.goIdle()
  }

  /** 接回页面释放、重新加载前还在放的场景；队列已经不归它时什么都不做 */
  restore(mode: RoamingMode, songIds: readonly string[]): void {
    const session: Session = { mode, account: this.port.accountKey(), songIds: new Set(songIds) }
    if (this.playing || this.starting || !this.isStillPlaying(session)) return
    this.playing = session
    this.callbacks.onState({ mode, starting: false })
    this.check()
  }

  /** 正在放的场景，页面释放前交出去 */
  session(): RoamingSession | null {
    return this.playing && { modeId: this.playing.mode.id, songIds: [...this.playing.songIds] }
  }

  /** 队列、当前歌或账号变了之后调用：队列不归电台就停下，快放完就补歌 */
  check(): void {
    this.handoffWaiter?.()
    const session = this.playing
    if (!session || this.starting) return
    if (!this.isStillPlaying(session)) {
      this.stop()
      return
    }
    const currentId = this.port.currentId()
    if (this.refillBlockedAt !== currentId) this.refillBlockedAt = null
    if (currentId !== null && !this.refilling && this.refillBlockedAt === null && this.isRunningLow()) {
      void this.refill(session, currentId)
    }
  }

  private isRunningLow(): boolean {
    const remaining = this.port.remaining()
    return remaining !== null && remaining <= ROAMING_REFILL_THRESHOLD
  }

  private beginRun(): number {
    this.refilling = false
    this.refillBlockedAt = null
    this.starting = false
    const run = ++this.run
    // 上一次开播若还在等队列交接，让它立刻发现自己已经作废
    this.handoffWaiter?.()
    return run
  }

  private goIdle(): void {
    this.playing = null
    this.callbacks.onState(IDLE)
  }

  /** 取第一批歌并交给播放器，等队列真的换成这批歌才算开播 */
  private async open(session: Session, run: number): Promise<OpenResult> {
    const queueAtRequest = this.port.queueIds()
    let songs: TrackInfo[]
    try {
      // 拿到第一批就开播，不等队列凑满：后面的歌边放边补
      songs = await this.collectNewSongs(session, run)
    } catch (error) {
      return { kind: 'failed', failure: 'start_failed', error }
    }
    if (run !== this.run) return { kind: 'superseded' }
    if (songs.length === 0) return { kind: 'failed', failure: 'empty' }
    if (!sameIds(this.port.queueIds(), queueAtRequest) || this.port.accountKey() !== session.account) {
      return { kind: 'superseded' }
    }
    this.port.play(songs)
    if (!await this.waitForHandoff(session, run)) return { kind: 'failed', failure: 'not_played' }
    if (run === this.run) this.port.turnOffHeartbeat()
    return { kind: 'opened' }
  }

  /** 平时换队列是立刻生效的；局域网房间里要等主控把新队列发回来 */
  private waitForHandoff(session: Session, run: number): Promise<boolean> {
    if (this.ownsQueue(session)) return Promise.resolve(true)
    return new Promise(resolve => {
      const finish = (done: boolean) => {
        clearTimeout(timer)
        this.handoffWaiter = null
        resolve(done)
      }
      const timer = setTimeout(() => finish(false), ROAMING_HANDOFF_TIMEOUT_MS)
      this.handoffWaiter = () => {
        if (run !== this.run || this.ownsQueue(session)) finish(true)
      }
    })
  }

  private async refill(session: Session, currentId: string): Promise<void> {
    const run = this.run
    const queueAtRequest = this.port.queueIds()
    this.refilling = true
    const added = await this.collectNewSongs(session, run, new Set(queueAtRequest)).catch((): TrackInfo[] => [])
    const queueKept = run === this.run && sameIds(this.port.queueIds(), queueAtRequest)
    // 这批歌是给发请求时的队列取的。取歌期间队列变了就作废，也不算放过，之后还能再取到
    if (!queueKept) for (const song of added) session.songIds.delete(song.id)
    if (run !== this.run) return
    // 退出或换了账号时这批是上一个账号的推荐，交给 check 停下电台
    const accepted = this.port.accountKey() !== session.account || this.appendRefill(added, queueKept)
    if (!accepted) this.refillBlockedAt = currentId
    this.refilling = false
    this.check()
  }

  /** 没取到歌，或者加歌没有立刻生效（局域网房间要等主控确认，也可能被拒绝）时返回 false，等下一首再补 */
  private appendRefill(added: TrackInfo[], queueKept: boolean): boolean {
    if (added.length === 0) return false
    if (!queueKept) return true
    const before = this.port.queueIds()
    this.port.append(added)
    return !sameIds(this.port.queueIds(), before)
  }

  /** 队列里电台的歌占多数才算还归电台；用户手动加减几首歌不会让电台停掉 */
  private ownsQueue(session: Session): boolean {
    const ids = this.port.queueIds()
    return ids.filter(id => session.songIds.has(id)).length * 2 > ids.length
  }

  private isStillPlaying(session: Session): boolean {
    return this.ownsQueue(session) && this.port.accountKey() === session.account
  }

  /** 取歌直到拿到没放过的；试满几轮都没有就返回空 */
  private async collectNewSongs(session: Session, run: number, queued: ReadonlySet<string> = new Set()): Promise<TrackInfo[]> {
    for (let round = 0; round < ROAMING_MAX_FETCH_ROUNDS && run === this.run; round++) {
      const batch = await this.callbacks.fetchBatch(session.mode)
      const fresh = batch.filter(song => {
        if (session.songIds.has(song.id)) return false
        session.songIds.add(song.id)
        return !queued.has(song.id)
      })
      if (fresh.length > 0) return fresh
    }
    return []
  }
}
