// 看两份内容是不是同一首歌
import { resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import type { TrackInfo } from '@/types/track'

type SongIdentity = Pick<TrackInfo, 'id'> & Partial<Pick<TrackInfo, 'album' | 'source' | 'syncPayload'>>

/**
 * 从同步来的播放历史放起的多集视频，每一集的编号都一样，都知道是哪一集又不一样时才是两首，和后端的认法一样。
 * 整个视频放起来以后播放器才查出是哪一集，和没查出来的仍是同一首
 */
export function isSameSong(left: SongIdentity, right: SongIdentity): boolean {
  if (left.id !== right.id) return false
  const [part, other] = [resolveBiliVideoSkipCid(left), resolveBiliVideoSkipCid(right)]
  return !part || !other || part === other
}

/** 一组歌，`find` 找出里面的那一份，连哪一集也一样的优先 */
export class SongIndex<T extends SongIdentity> {
  private readonly byId = new Map<string, T[]>()

  constructor(songs: readonly T[]) {
    songs.forEach(song => this.add(song))
  }

  add(song: T): void {
    const same = this.byId.get(song.id)
    if (same) same.push(song)
    else this.byId.set(song.id, [song])
  }

  find(song: SongIdentity): T | undefined {
    const same = this.byId.get(song.id) ?? []
    const part = same.length > 1 ? resolveBiliVideoSkipCid(song) : null
    return same.find(item => part && resolveBiliVideoSkipCid(item) === part) ?? same.find(item => isSameSong(item, song))
  }
}
