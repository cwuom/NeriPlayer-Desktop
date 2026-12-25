import type { TrackInfo } from '@/types/track'
import { bestMatch } from '../app/songMatch'
import { homeOf, type LxPlatform, type LxSongId } from './platforms'
import { searchLxPlatform } from './search'

const MAX_MATCHES = 200
const MISS_MS = 10 * 60 * 1000

/** 一首歌在洛雪各个平台上的编号。对应关系找到以后会记住，换脚本、换音质都不用重新搜 */
export class LxMatches {
  private readonly matches = new Map<string, { id: LxSongId | null, foundAt: number }>()
  /** 几个音质会同时来问同一首歌，每个平台一次只搜一回 */
  private readonly searching = new Map<LxPlatform, Promise<unknown>>()

  constructor(private readonly now: () => number = Date.now, private readonly search = searchLxPlatform) {}

  async idOn(platform: LxPlatform, track: TrackInfo): Promise<LxSongId | null> {
    const home = homeOf(track)
    if (home?.platform === platform) return home.id
    const before = this.searching.get(platform) ?? Promise.resolve()
    const found = before.then(() => this.matched(platform, track))
    this.searching.set(platform, found)
    return found
  }

  private async matched(platform: LxPlatform, track: TrackInfo): Promise<LxSongId | null> {
    const key = `${platform}|${track.id}|${track.title}`
    const known = this.matches.get(key)
    // 没搜到也记一会儿，否则每次播放同一首歌都要重新搜；但可能只是当时网络不好，过后再试
    if (known && (known.id || this.now() - known.foundAt < MISS_MS)) {
      this.keep(key, known)
      return known.id
    }
    try {
      // 歌名、歌手和时长都要对上，宁可放不了也不放错歌
      const found = await bestMatch(track, query => this.search(platform, query))
      const id = found?.sure ? found.song.id : null
      this.keep(key, { id, foundAt: this.now() })
      return id
    } catch {
      return null
    }
  }

  private keep(key: string, match: { id: LxSongId | null, foundAt: number }): void {
    this.matches.delete(key)
    this.matches.set(key, match)
    if (this.matches.size > MAX_MATCHES) this.matches.delete(this.matches.keys().next().value as string)
  }
}
