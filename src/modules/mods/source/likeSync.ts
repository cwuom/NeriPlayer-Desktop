// 一个平台账号和应用收藏的双向同步。没告诉成时应用里的收藏不受影响
import { EXPIRED, ModFailure, toModFailure } from '../failure'
import { changesOf, compared, done, emptyLedger, missed, type LikeChange, type LikeLedger } from './likeLedger'

/** 开关关掉了或者退出了登录，剩下的不用再送 */
export const LIKES_OFF = 'likes-off'

const CHUNK = 100
const MAX_CHECKED = 1_000
/** 连着几首都没成功，多半是断网或者被限流，先停下 */
const MAX_MISSES = 3
/** 一次说这么多首都不喜欢了，更像是模组出了错 */
const MAX_REMOVED = 20
const STOPPED = 'mod is not running'
/** 连收藏歌单都还没有，第一次收藏时才会建 */
export const NO_FAVORITES: ReadonlyMap<string, never> = new Map<string, never>()

export interface LikePlatform<Song> {
  like(song: Song, liked: boolean): Promise<void>
  /** 和给出的歌一一对应，说不准的是 null */
  liked(songs: readonly Song[]): Promise<(boolean | null)[]>
  /** 已经不在收藏里的歌只剩编号，取消喜欢有编号就够了 */
  bare(id: string): Song
  note(message: string): void
  /** 没告诉成。应用里的收藏已经改好，让用户知道平台那边没有跟上 */
  tell(error: ModFailure): void
}

/** 应用里的「我喜欢的音乐」中属于这个平台的歌，按歌曲编号 */
export interface ModFavorites<Song> {
  /** 读不出来时是 null，不能当成一首都没有；还没有收藏歌单时是 `NO_FAVORITES`。没有变化时给的是同一份 */
  current(): Promise<ReadonlyMap<string, Song> | null>
  add(songs: readonly Song[]): Promise<void>
  remove(songs: readonly Song[]): Promise<void>
}

export interface LikeBook {
  read(): Promise<LikeLedger>
  write(ledger: LikeLedger): Promise<void>
}

const concernsEverySong = ({ code, message }: ModFailure): boolean =>
  code === EXPIRED || code === LIKES_OFF || !!code?.startsWith('denied:') || message === STOPPED

/** 一轮里不管几首没成，只告诉用户一次 */
interface Round { failure: ModFailure | null, misses: number }

/** 调用的地方保证同一时间只做一件 */
export class LikeSync<Song> {
  private loaded: LikeLedger | null = null
  private readonly resting = new Map<string, boolean>()
  /** 上次核对以后刚写过的。平台的列表可能还没跟上，这时它说没有不能信，不然刚收藏的会被删掉 */
  private written = new Set<string>()
  private readonly seen = new Set<string>()
  /** 已经告诉平台、还没写进记录的 */
  private unsaved = false
  private stopped = false

  constructor(
    private readonly platform: LikePlatform<Song>, private readonly favorites: ModFavorites<Song>, private readonly book: LikeBook,
  ) {}

  /**
   * 关掉了开关，或者换了账号。告诉过平台的马上记下来，还在路上的回答不再算数：
   * 那是以前的账号说的，拿来改收藏会删错歌
   */
  stop(): void {
    if (this.unsaved) void this.record()
    this.stopped = true
  }

  private goingOn(): void {
    if (this.stopped) throw new ModFailure('syncing likes is off', LIKES_OFF)
  }

  /** 记录读不出来时先不同步，下次再读。当成没有记录的话，早就喜欢了的歌会全部重新送一遍 */
  private async ready(): Promise<LikeLedger | null> {
    if (!this.loaded) await this.quietly(async () => { this.loaded = await this.book.read() })
    await this.forgetLost()
    return this.loaded
  }

  /**
   * 收藏歌单建了就删不掉。以前对上过歌现在却没有歌单，是资料库丢了或者换了一个，要从头对起，
   * 不然账号里喜欢的歌会被当成用户自己取消的，一首首全部取消
   */
  private async forgetLost(): Promise<void> {
    const { loaded } = this
    if (!loaded || !(loaded.shared.size || loaded.failed.size) || await this.favorites.current() !== NO_FAVORITES) return
    this.loaded = emptyLedger(loaded.account)
    await this.record()
  }

  /** 把用户改了的告诉平台 */
  async push(): Promise<void> {
    const ledger = await this.ready()
    const local = ledger && await this.favorites.current()
    const changes = local ? changesOf(ledger, local, this.resting) : []
    if (!changes.length) return
    const round: Round = { failure: null, misses: 0 }
    for (const change of changes) if (!await this.send(change, round)) break
    await this.record()
    if (round.failure && !this.stopped) this.platform.tell(round.failure)
  }

  /** 返回 false 时剩下的先不送 */
  private async send(change: LikeChange, round: Round): Promise<boolean> {
    const current = await this.favorites.current()
    if (!current || this.stopped) return false
    // 前面的还在路上时，用户可能又改了主意
    if (current.has(change.id) !== change.liked) return true
    const error = await this.attempt(change, current.get(change.id))
    if (error) return this.goOn(change, error, round)
    round.misses = 0
    return true
  }

  private async attempt(change: LikeChange, song: Song | undefined): Promise<ModFailure | null> {
    try {
      await this.platform.like(song ?? this.platform.bare(change.id), change.liked)
    } catch (error) {
      return toModFailure(error)
    }
    this.loaded = done(this.loaded!, change)
    this.unsaved = true
    this.resting.delete(change.id)
    this.written.add(change.id)
    return null
  }

  private goOn(change: LikeChange, error: ModFailure, round: Round): boolean {
    if (error.code === LIKES_OFF) return false
    if (change.told) round.failure ??= error
    if (concernsEverySong(error)) return false
    this.loaded = missed(this.loaded!, change)
    this.unsaved = true
    this.resting.set(change.id, change.liked)
    return ++round.misses < MAX_MISSES
  }

  /** 问平台收藏着的歌还在不在，后来在别处取消了的，应用里也拿掉。收藏很多时一次问一段，下次接着问。没问成时是 false */
  async check(): Promise<boolean> {
    const ledger = await this.ready()
    const all = ledger && await this.favorites.current()
    if (!all) return false
    const start = ledger.next < all.size ? ledger.next : 0
    const asked = new Map([...all].slice(start, start + MAX_CHECKED))
    return this.quietly(async () => {
      const answers = new Map<string, boolean>()
      const songs = [...asked]
      for (let from = 0; from < songs.length; from += CHUNK) await this.ask(new Map(songs.slice(from, from + CHUNK)), answers)
      for (const [id, liked] of answers) if (!liked && this.written.has(id)) answers.delete(id)
      const end = start + asked.size
      await this.absorb(answers, asked, end < all.size ? end : 0)
      // 还没轮到的要继续防着
      this.written = new Set([...this.written].filter(id => all.has(id) && !asked.has(id)))
    })
  }

  /** 正在放的这首在平台那边是不是已经喜欢了。没问成或者中途切了歌的，下次放到时再问 */
  async look(id: string, song: Song): Promise<void> {
    if (this.written.has(id) || this.seen.has(id)) return
    const ledger = await this.ready()
    const local = ledger && await this.favorites.current()
    if (!local || local.has(id)) return
    await this.quietly(async () => {
      const [asked, answers] = [new Map([[id, song]]), new Map<string, boolean>()]
      await this.ask(asked, answers)
      await this.absorb(answers, asked, ledger.next)
      this.seen.add(id)
    })
  }

  /** 没问成、应用里的收藏没改成，都只写进日志，下次再来 */
  private async quietly(work: () => Promise<void>): Promise<boolean> {
    try {
      await work()
      return true
    } catch (error) {
      this.platform.note(`liked: ${toModFailure(error).message}`)
      return false
    }
  }

  private async ask(songs: ReadonlyMap<string, Song>, into: Map<string, boolean>): Promise<void> {
    const answers = await this.platform.liked([...songs.values()])
    this.goingOn()
    // 数量对不上就不知道哪个是哪首的
    if (answers.length !== songs.size) throw new ModFailure('liked must return one answer for every song')
    let index = 0
    for (const id of songs.keys()) {
      const liked = answers[index++]
      if (liked !== null) into.set(id, liked)
    }
  }

  /** 先改应用里的收藏，确认改好了才记账。反过来的话，没改成的会被当成用户自己取消的 */
  private async absorb(answers: ReadonlyMap<string, boolean>, songs: ReadonlyMap<string, Song>, next: number): Promise<void> {
    const local = await this.favorites.current()
    if (!local) return
    const news = compared(this.loaded!, answers, local)
    const change = async (ids: readonly string[], work: (songs: readonly Song[]) => Promise<void>): Promise<void> => {
      for (const song of ids.flatMap(id => songs.get(id) ?? [])) {
        // 一首首改的时候也可能停下
        this.goingOn()
        await work([song])
      }
    }
    const removing = this.believed(news.remove)
    await change(news.add, added => this.favorites.add(added))
    await change(removing, gone => this.favorites.remove(gone))
    const now = await this.favorites.current()
    if (!now) return
    const shared = new Set([...news.ledger.shared, ...news.add.filter(id => now.has(id))])
    for (const id of removing) if (!now.has(id)) shared.delete(id)
    this.loaded = { ...news.ledger, shared, next }
    await this.record()
  }

  /** 一下子全没了，多半是平台答错了 */
  private believed(gone: readonly string[]): readonly string[] {
    if (gone.length <= MAX_REMOVED) return gone
    this.platform.note(`liked: ${gone.length} songs at once are gone, keeping them`)
    return []
  }

  /** 空间满了记不下来时，这次打开期间仍然照内存里的来，下次有变化再写 */
  private async record(): Promise<void> {
    if (this.stopped) return
    this.unsaved = false
    try {
      await this.book.write(this.loaded!)
    } catch (error) {
      this.platform.note(`likes: ${toModFailure(error).message}`)
    }
  }
}
