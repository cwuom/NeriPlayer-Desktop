// 私人漫游电台：选定一个模式后持续播放，队列快见底时自动补歌（对齐 Android NeteaseRoamingStation）。
//
// 电台不接管播放器，只往普通队列里放歌并盯着队列：用户换了别的歌单播放（队列编号变了），电台随即自己停下，
// 不会往别人的队列里塞歌；在电台的队列里手动加歌、删歌不影响它。取歌要走网络，回来时队列或账号可能已经换了，
// 所以每次往播放器写之前都要核对队列还是发请求时的那个、账号也没变，否则这批歌作废
import type { TrackInfo } from '@/types/track'
import type { RoamingMode } from './roamingModes'

/** 当前歌后面只剩这么多首时补下一批 */
export const ROAMING_REFILL_THRESHOLD = 2
/** 凑一批歌最多请求几次：接口一次最多回 3 首，还可能和已有的重复 */
export const ROAMING_MAX_FETCH_ROUNDS = 4
/** 局域网房间里换队列、加歌都要等主控确认，超过这个时间就当作没成 */
export const ROAMING_HANDOFF_TIMEOUT_MS = 10_000
/** 提示没播成之后，主控又在这段时间里答应了，电台照样接上；再晚就不认了 */
export const ROAMING_LATE_HANDOFF_MS = 60_000

/** 电台放的是什么。网易云漫游是一个场景，模组的电台是它自己的音源 */
export interface StationMode { id: string }

/** 「不喜欢」名单对电台的作用：拦下的歌不进队列，也不算放过，放出来以后还能再取到 */
export interface RoamingDislikes {
  blocks: (song: TrackInfo) => boolean
  /** 正拦着的条目 */
  blockedKeys: () => ReadonlySet<string>
  /** 一次取歌有了结果：`held` 被拦下，`used` 进了队列。作废的不用调用 */
  settle: (held: readonly TrackInfo[], used: readonly TrackInfo[]) => void
}

/** 电台对播放器的全部依赖，便于在测试里替换 */
export interface RoamingPlayerPort<Mode extends StationMode = RoamingMode> {
  /** 当前队列的歌曲 id，按队列原顺序 */
  queueIds: () => string[]
  /** 队列的编号，队列被整个换掉时会变，手动增删歌曲不变 */
  queueEpoch: () => number
  currentId: () => string | null
  /** 按实际播放顺序，当前歌后面还会放几首，切歌时会跳过的不算；当前歌不在队列里时为 null */
  remaining: () => number | null
  /** 这个场景用的账号的标识，退出或换号后会变；未登录为 null */
  accountKey: (mode: Mode) => string | null
  /** 返回 false 表示播放器没接、队列没动（例如一起听里不能控制播放），原因由播放器自己提示 */
  play: (songs: TrackInfo[]) => boolean
  /** 加歌可能是异步的，真正加进去之前要再问一次 stillWanted */
  append: (songs: TrackInfo[], stillWanted: () => boolean) => void
  dislikes: RoamingDislikes
  /** 心动模式会往当前歌后面插自己的歌，和电台抢同一个队列；电台的歌真的进了队列才关 */
  turnOffHeartbeat: () => void
}

/** mode 为 null 表示电台没在播；starting 只在开播取第一批歌期间为 true */
export interface RoamingState<Mode extends StationMode = RoamingMode> {
  mode: Mode | null
  starting: boolean
}

/** 页面释放、重新加载前后要带过去的场景 */
export interface RoamingSession {
  modeId: string
  songIds: string[]
}

/** all_disliked：取到的歌都被「不喜欢」名单拦下了 */
export type RoamingFailure = 'start_failed' | 'empty' | 'all_disliked' | 'not_played'

export interface RoamingCallbacks<Mode extends StationMode = RoamingMode> {
  fetchBatch: (mode: Mode) => Promise<TrackInfo[]>
  onState: (state: RoamingState<Mode>) => void
  onFailure: (failure: RoamingFailure, error: unknown) => void
}

/** 一次选定的场景，连同它放进队列的歌 */
interface Session<Mode extends StationMode> {
  mode: Mode
  account: string | null
  /** 放过的歌，给新一批去重 */
  songIds: Set<string>
  /** 这个场景的歌进队列时的队列编号，变了就说明队列已经不归它 */
  queueEpoch: number
  /** 已经要求加进队列、还没在队列里看到的歌：局域网房间要等主控确认，也可能被拒绝或者很晚才答应 */
  unconfirmed: Set<string>
  /** 补歌失败后同一首歌上不再重试，等切到下一首或名单里有放出来的再试，免得弱网下连续打接口 */
  refillBlockedAt: string | null
  /** 上次补歌取到、却全被名单拦下的歌。其中有放出来的，同一首歌上也值得再试一次，不然只剩一首时再也补不上 */
  held: readonly TrackInfo[]
  /** 上次补歌没有取成（例如断网）时名单拦着哪些。不知道本来会取到什么，所以放出来任何一条都值得马上再试 */
  blockedAtFailure: ReadonlySet<string> | null
}

/** 取到的一批没放过的歌 */
interface NewSongs {
  songs: TrackInfo[]
  /** 被名单拦下的 */
  held: TrackInfo[]
}

/** 发请求时的队列，歌取回来后用它判断队列有没有变过 */
interface QueueSnapshot {
  ids: string[]
  epoch: number
}

/** 等主控确认超时的那次开播，主控可能只是答复得慢 */
interface LateHandoff<Mode extends StationMode> {
  session: Session<Mode>
  epochBefore: number
  expiresAt: number
}

type OpenResult =
  | { kind: 'opened' }
  /** 用户在这期间改播别的、换了账号，或者播放器没接 */
  | { kind: 'superseded' }
  | { kind: 'failed'; failure: RoamingFailure; error?: unknown }

/** taken 换上了这批歌；lost 换上的是别的歌单；timeout 一直没动静 */
type Handoff = 'taken' | 'lost' | 'timeout'

const IDLE = { mode: null, starting: false }

function sameIds(first: readonly string[], second: readonly string[]): boolean {
  return first.length === second.length && first.every((id, index) => id === second[index])
}

function sameSet(first: ReadonlySet<string>, second: ReadonlySet<string>): boolean {
  return first.size === second.size && [...first].every(id => second.has(id))
}

export class RoamingStation<Mode extends StationMode = RoamingMode> {
  /** 歌已经进了队列、正在补歌的场景；新场景真正开播之前一直是旧的那个 */
  private playing: Session<Mode> | null = null
  /** 每次开播、结束 +1，作废上一轮还在途的请求 */
  private run = 0
  private starting = false
  private refilling = false
  private handoffWaiter: (() => void) | null = null
  private late: LateHandoff<Mode> | null = null

  constructor(
    private readonly port: RoamingPlayerPort<Mode>,
    private readonly callbacks: RoamingCallbacks<Mode>,
  ) {}

  async start(mode: Mode): Promise<void> {
    const run = this.beginRun()
    const previous = this.playing
    const next = this.newSession(mode)
    this.starting = true
    this.callbacks.onState({ mode, starting: true })
    const result = await this.open(next, run)
    if (run !== this.run) return
    this.starting = false
    const current = result.kind === 'opened' ? next : this.stillPlayingOrNull(previous)
    this.playing = current
    // 换场景没换成又接回来时，断网的可以马上再试；被名单拦下的再取还是那些，不能再算一次跳过
    if (current && current.held.length === 0) current.refillBlockedAt = null
    this.callbacks.onState({ mode: current?.mode ?? null, starting: false })
    if (result.kind === 'failed') this.callbacks.onFailure(result.failure, result.error)
    this.check()
  }

  stop(): void {
    this.beginRun()
    this.goIdle()
  }

  /** 接回页面释放、重新加载前还在放的场景；队列期间有没有被换掉由调用方核对，一首它的歌都没有时什么都不做 */
  restore(mode: Mode, songIds: readonly string[]): void {
    const session = this.newSession(mode, songIds)
    if (this.playing || this.starting || !this.port.queueIds().some(id => session.songIds.has(id))) return
    this.playing = session
    this.callbacks.onState({ mode, starting: false })
    this.check()
  }

  /** 正在放的场景，页面释放前交出去；还没进队列的歌不算放过 */
  session(): RoamingSession | null {
    const session = this.playing
    return session && {
      modeId: session.mode.id,
      songIds: [...session.songIds].filter(id => !session.unconfirmed.has(id)),
    }
  }

  /** 队列、当前歌或账号变了之后调用：队列不归电台就停下，快放完就补歌 */
  check(): void {
    this.handoffWaiter?.()
    this.adoptLateHandoff()
    const session = this.playing
    if (!session) return
    this.confirmQueued(session)
    if (this.starting) return
    if (!this.isStillPlaying(session)) {
      this.stop()
      return
    }
    const currentId = this.port.currentId()
    if (session.refillBlockedAt !== currentId || this.hasFreed(session)) session.refillBlockedAt = null
    if (currentId !== null && !this.refilling && session.refillBlockedAt === null && this.isRunningLow()) {
      void this.refill(session, currentId)
    }
  }

  /** 上次补歌以后，名单里有没有放出来的 */
  private hasFreed({ held, blockedAtFailure }: Session<Mode>): boolean {
    if (held.some(song => !this.port.dislikes.blocks(song))) return true
    if (!blockedAtFailure) return false
    const blocked = this.port.dislikes.blockedKeys()
    return [...blockedAtFailure].some(key => !blocked.has(key))
  }

  private isRunningLow(): boolean {
    const remaining = this.port.remaining()
    return remaining !== null && remaining <= ROAMING_REFILL_THRESHOLD
  }

  private newSession(mode: Mode, songIds: readonly string[] = []): Session<Mode> {
    return {
      mode,
      account: this.port.accountKey(mode),
      songIds: new Set(songIds),
      queueEpoch: this.port.queueEpoch(),
      unconfirmed: new Set(),
      refillBlockedAt: null,
      held: [],
      blockedAtFailure: null,
    }
  }

  private queueSnapshot(): QueueSnapshot {
    return { ids: this.port.queueIds(), epoch: this.port.queueEpoch() }
  }

  /** 同一个歌单重新播放时歌曲一样、编号不同，也算换过队列 */
  private queueKept(snapshot: QueueSnapshot): boolean {
    return this.port.queueEpoch() === snapshot.epoch && sameIds(this.port.queueIds(), snapshot.ids)
  }

  private beginRun(): number {
    this.refilling = false
    this.starting = false
    this.late = null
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
  private async open(session: Session<Mode>, run: number): Promise<OpenResult> {
    const queueAtRequest = this.queueSnapshot()
    let batch: NewSongs
    try {
      // 拿到第一批就开播，不等队列凑满：后面的歌边放边补
      batch = await this.collectNewSongs(session, run)
    } catch (error) {
      return { kind: 'failed', failure: 'start_failed', error }
    }
    if (run !== this.run) return { kind: 'superseded' }
    if (!this.queueKept(queueAtRequest) || this.port.accountKey(session.mode) !== session.account) {
      return { kind: 'superseded' }
    }
    if (batch.songs.length === 0) {
      this.port.dislikes.settle(batch.held, [])
      return { kind: 'failed', failure: batch.held.length > 0 ? 'all_disliked' : 'empty' }
    }
    if (!this.port.play(batch.songs)) return { kind: 'superseded' }
    const result = await this.finishHandoff(session, run, queueAtRequest.epoch)
    if (result.kind === 'opened') this.port.dislikes.settle(batch.held, batch.songs)
    return result
  }

  /** 等队列换成这批歌；超时先算没放成，记下来以便主控晚到时接上 */
  private async finishHandoff(session: Session<Mode>, run: number, epochBefore: number): Promise<OpenResult> {
    const handoff = await this.waitForHandoff(session, run, epochBefore)
    if (handoff === 'timeout') {
      this.late = { session, epochBefore, expiresAt: Date.now() + ROAMING_LATE_HANDOFF_MS }
      return { kind: 'failed', failure: 'not_played' }
    }
    if (handoff === 'lost' || run !== this.run) return { kind: 'superseded' }
    this.port.turnOffHeartbeat()
    return { kind: 'opened' }
  }

  /**
   * 主控过了时限才换上这批歌：歌已经在放，电台就得接着管，不然放完就停。
   * 先换上了别的歌单就不再等：主控只接受基于最新队列的替换，晚到的这次已经过期
   */
  private adoptLateHandoff(): void {
    const late = this.late
    if (!late) return
    const { session, epochBefore, expiresAt } = late
    if (Date.now() > expiresAt || this.port.accountKey(session.mode) !== session.account) {
      this.late = null
      return
    }
    const handoff = this.takeQueue(session, epochBefore)
    if (handoff === 'lost') this.late = null
    if (handoff !== 'taken') return
    this.beginRun()
    this.playing = session
    this.callbacks.onState({ mode: session.mode, starting: false })
    this.port.turnOffHeartbeat()
  }

  /** 平时换队列是立刻生效的；局域网房间里要等主控把新队列发回来 */
  private waitForHandoff(session: Session<Mode>, run: number, epochBefore: number): Promise<Handoff> {
    const immediate = this.takeQueue(session, epochBefore)
    if (immediate) return Promise.resolve(immediate)
    return new Promise(resolve => {
      const finish = (handoff: Handoff) => {
        clearTimeout(timer)
        this.handoffWaiter = null
        resolve(handoff)
      }
      const timer = setTimeout(() => finish('timeout'), ROAMING_HANDOFF_TIMEOUT_MS)
      this.handoffWaiter = () => {
        const handoff = run === this.run ? this.takeQueue(session, epochBefore) : 'lost'
        if (handoff) finish(handoff)
      }
    })
  }

  /**
   * 队列编号变了才算换过；换上的正好是这批歌就归电台，记下编号。多了或少了歌的是别的歌单：
   * 等待期间用户又点了别的，或者房间里别人换的，里面有几首相同也不能接管。还没换过返回 null
   */
  private takeQueue(session: Session<Mode>, epochBefore: number): 'taken' | 'lost' | null {
    const { ids, epoch } = this.queueSnapshot()
    if (epoch === epochBefore) return null
    const queued = new Set(ids)
    if (queued.size !== session.songIds.size || !ids.every(id => session.songIds.has(id))) return 'lost'
    session.queueEpoch = epoch
    return 'taken'
  }

  private async refill(session: Session<Mode>, currentId: string): Promise<void> {
    const run = this.run
    const queueAtRequest = this.queueSnapshot()
    const blockedAtRequest = this.port.dislikes.blockedKeys()
    this.refilling = true
    const added = await this.collectNewSongs(session, run, new Set(queueAtRequest.ids)).catch(() => null)
    const queueKept = run === this.run && this.queueKept(queueAtRequest)
    // 这批歌是给发请求时的队列取的。取歌期间队列变了就作废，也不算放过，之后还能再取到
    if (added && !queueKept) this.forget(session, added.songs)
    if (run !== this.run) return
    // 退出或换了账号时这批是上一个账号的推荐，交给 check 停下电台
    const accepted = this.port.accountKey(session.mode) !== session.account || this.appendRefill(session, added, queueKept)
    if (!accepted) this.pauseRefill(session, currentId, added, blockedAtRequest)
    this.refilling = false
    this.check()
  }

  /** 这首歌上先不再补，记下怎样才值得提前再试；`added` 为 null 是没有取成 */
  private pauseRefill(
    session: Session<Mode>, currentId: string, added: NewSongs | null, blockedAtRequest: ReadonlySet<string>,
  ): void {
    session.refillBlockedAt = currentId
    session.held = added?.held ?? []
    session.blockedAtFailure = added ? null : blockedAtRequest
    // 放完这首就没有了，说一声是名单拦的，不然看着像电台自己停了
    if (session.held.length > 0 && this.port.remaining() === 0) this.callbacks.onFailure('all_disliked', undefined)
  }

  /** 没取到歌，或者加歌没有立刻生效（局域网房间要等主控确认，也可能被拒绝）时返回 false，等下一首再补 */
  private appendRefill(session: Session<Mode>, added: NewSongs | null, queueKept: boolean): boolean {
    if (!added || added.songs.length + added.held.length === 0) return false
    if (!queueKept) return true
    const { songs, held } = added
    if (songs.length === 0) {
      this.port.dislikes.settle(held, [])
      return false
    }
    const before = this.port.queueIds()
    const run = this.run
    this.port.append(songs, () => run === this.run && this.isStillPlaying(session))
    for (const song of songs) session.unconfirmed.add(song.id)
    this.confirmQueued(session)
    if (session.unconfirmed.size > 0) setTimeout(() => this.forgetRejected(session, songs), ROAMING_HANDOFF_TIMEOUT_MS)
    if (sameIds(this.port.queueIds(), before)) return false
    this.port.dislikes.settle(held, songs)
    return true
  }

  /** 进了队列就算放过，哪怕之前等太久已经当作被拒绝：用户随后删掉它，也不会再加回来 */
  private confirmQueued(session: Session<Mode>): void {
    if (session.unconfirmed.size === 0) return
    for (const id of this.port.queueIds()) if (session.unconfirmed.delete(id)) session.songIds.add(id)
  }

  /** 等了这么久还没进队列，先当作被主控拒绝。标记留着，主控晚些答应时还认得出来 */
  private forgetRejected(session: Session<Mode>, songs: readonly TrackInfo[]): void {
    this.forget(session, songs.filter(song => session.unconfirmed.has(song.id)))
  }

  /** 不算放过，之后还能再取到；已经在队列里的除外 */
  private forget(session: Session<Mode>, songs: readonly TrackInfo[]): void {
    const queued = new Set(this.port.queueIds())
    for (const { id } of songs) if (!queued.has(id)) session.songIds.delete(id)
  }

  /** 队列还是放电台时的那个就归电台，不看里面有多少是电台的歌；全部删光则没有可接着放的了 */
  private isStillPlaying(session: Session<Mode>): boolean {
    return this.port.queueEpoch() === session.queueEpoch
      && this.port.queueIds().length > 0
      && this.port.accountKey(session.mode) === session.account
  }

  /** 新场景没开起来时，旧场景的歌多半还在放，接着给它补歌，别让它放完就停 */
  private stillPlayingOrNull(previous: Session<Mode> | null): Session<Mode> | null {
    return previous && this.isStillPlaying(previous) ? previous : null
  }

  /** 一次取回来的歌里没放过的：要放的马上记作放过，名单拦下的另外放着，放出来以后还能再取到 */
  private sortBatch(batch: readonly TrackInfo[], { songIds }: Session<Mode>, queued: ReadonlySet<string>): NewSongs {
    const songs: TrackInfo[] = []
    const held: TrackInfo[] = []
    for (const song of batch) {
      if (songIds.has(song.id)) continue
      if (!queued.has(song.id) && this.port.dislikes.blocks(song)) {
        held.push(song)
        continue
      }
      songIds.add(song.id)
      if (!queued.has(song.id)) songs.push(song)
    }
    return { songs, held }
  }

  /** 取歌直到拿到没放过、也不在名单里的；试满几轮都没有就只带回被拦下的 */
  private async collectNewSongs(session: Session<Mode>, run: number, queued: ReadonlySet<string> = new Set()): Promise<NewSongs> {
    const held = new Map<string, TrackInfo>()
    let lastHeld: ReadonlySet<string> = new Set()
    for (let round = 0; round < ROAMING_MAX_FETCH_ROUNDS && run === this.run; round++) {
      const batch = this.sortBatch(await this.callbacks.fetchBatch(session.mode), session, queued)
      for (const song of batch.held) held.set(song.id, song)
      const heldNow = new Set(batch.held.map(song => song.id))
      // 没放过的又和上一次一样，都被名单拦着：有的音源每次都给同一批，再取也没有别的
      const givesTheSame = heldNow.size > 0 && sameSet(heldNow, lastHeld)
      if (batch.songs.length > 0 || givesTheSame) return { songs: batch.songs, held: [...held.values()] }
      lastHeld = heldNow
    }
    return { songs: [], held: [...held.values()] }
  }
}
