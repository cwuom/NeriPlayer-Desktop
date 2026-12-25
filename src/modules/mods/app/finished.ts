// 一首歌听了多久、有没有听完
import { PlatformPlayReportTracker, type PlatformPlayFinished, type PlatformPlayReportEvent } from '@/modules/playHistory/platformPlayReportTracker'

/** 换歌的一瞬间播放器会短暂地又报一次原来那首，被模组拦下的歌也只响一下，都不算听过 */
const HEARD_MS = 1_000

const isFinished = <T>(event: PlatformPlayReportEvent<T>): event is PlatformPlayFinished<T> => event.kind === 'finished'

/** 刚换歌时进度还停在上一首的片尾，不能算到新的这一首头上，等它动了再跟 */
export class FinishedSongs<T> {
  private key: string | null = null
  private staleMs: number | null = null

  constructor(private readonly tracker: PlatformPlayReportTracker<T>, private readonly keyOf: (song: T) => string) {}

  follow(song: T | null, playing: boolean, positionMs: number): PlatformPlayFinished<T>[] {
    const key = song && this.keyOf(song)
    if (key !== this.key) {
      this.key = key
      this.staleMs = positionMs
    }
    if (positionMs !== this.staleMs) this.staleMs = null
    return [
      ...this.tracker.onSongChanged(song), ...this.tracker.onPlayingChanged(playing),
      ...(this.staleMs === null ? this.tracker.onProgress(positionMs) : []),
    ].filter(isFinished).filter(({ completed, listenedMs }) => completed || listenedMs >= HEARD_MS)
  }
}
