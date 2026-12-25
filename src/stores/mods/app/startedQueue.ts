// 模组自己放的队列不再拿去问怎么排，不然会没完没了
import type { TrackInfo } from '@/types/track'

export class StartedQueue {
  private songs: string | null = null

  private keyOf = (songs: readonly TrackInfo[]): string => songs.map(({ id, playlistKey }) => `${id}|${playlistKey ?? ''}`).join('\n')

  mark(songs: readonly TrackInfo[]): void {
    this.songs = this.keyOf(songs)
  }

  /** 是模组放的那一个。只认一次 */
  take(songs: readonly TrackInfo[]): boolean {
    const mine = this.songs !== null && this.songs === this.keyOf(songs)
    this.songs = null
    return mine
  }

  forget(): void {
    this.songs = null
  }
}
