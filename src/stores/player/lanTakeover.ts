import type { TrackInfo } from '@/types/track'

/**
 * 局域网一起听接管播放器期间，本地的播放与队列操作都转成房间请求：
 * 播放引擎由后端房间会话按共同时刻驱动，本地直接改引擎会和其他设备分叉
 */
export interface LanTakeoverHandlers {
  toggle(): void
  pause(): void
  /** 睡眠定时、输出拔出等安全暂停：只停本机，不需要房间的播放控制权限 */
  suspend(): void
  resume(): void
  seek(positionMs: number): void
  next(): void
  previous(): void
  playTrack(track: TrackInfo): void
  playQueue(tracks: TrackInfo[], index: number): void
  playQueueItem(index: number): void
  addNext(track: TrackInfo): void
  addEnd(track: TrackInfo): void
  move(fromIndex: number, toIndex: number): void
  remove(index: number): void
  clear(): void
  setMode(repeatMode: 'off' | 'one' | 'all', shuffle: boolean): void
}

let handlers: LanTakeoverHandlers | null = null

export function setLanTakeover(next: LanTakeoverHandlers | null) {
  handlers = next
}

export function lanTakeover(): LanTakeoverHandlers | null {
  return handlers
}
