import type { RepeatMode, TrackInfo } from '@/types/track'

/** 落盘用的本机播放上下文 */
export interface LanPersistedSession {
  tracks: TrackInfo[]
  index: number
  current: TrackInfo | null
  positionMs: number
  repeat: RepeatMode
  shuffle: boolean
}

/** 一批歌放进队列的结果：`added` 首会接着播放，`refused` 首房间收不下或放不了 */
export interface QueueBatchResult {
  added: number
  refused: number
}

/**
 * 局域网一起听接管播放器期间，本地的播放与队列操作都转成房间请求：
 * 播放引擎由后端房间会话按共同时刻驱动，本地直接改引擎会和其他设备分叉
 */
export interface LanTakeoverHandlers {
  toggle(): void
  pause(): void
  /** 睡眠定时、输出拔出等安全暂停：成员只停本机，不需要房间的播放控制权限 */
  suspend(): void
  resume(): void
  seek(positionMs: number): void
  next(): void
  previous(): void
  playTrack(track: TrackInfo): void
  playQueue(tracks: TrackInfo[], index: number): void
  playQueueItem(index: number): void
  addNext(track: TrackInfo): void
  /** 按给定顺序接在正在播放的后面；没有权限或没发出去时返回 null，原因已经提示过 */
  addAllNext(tracks: TrackInfo[]): Promise<QueueBatchResult | null>
  /** @param stillWanted 提交给房间前再问一次，返回 false 就不加了：映射曲目是异步的，期间队列可能已经换过 */
  addEnd(track: TrackInfo, stillWanted?: () => boolean): void
  move(fromIndex: number, toIndex: number): void
  remove(index: number): void
  clear(): void
  setMode(repeatMode: 'off' | 'one' | 'all', shuffle: boolean): void
  /**
   * 成员进房前的本机播放；接管期间落盘用它而不是房间队列，
   * 未离房就退出时重启后仍回到自己的播放（房间里的私有曲目重启后也没有来源）
   */
  persistedSession(): LanPersistedSession | null
}

let handlers: LanTakeoverHandlers | null = null

export function setLanTakeover(next: LanTakeoverHandlers | null) {
  handlers = next
}

export function lanTakeover(): LanTakeoverHandlers | null {
  return handlers
}
