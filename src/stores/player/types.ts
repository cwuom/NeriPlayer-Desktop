import type { Ref } from 'vue'
import type { useSettingsStore } from '@/stores/settings'
import type { RepeatMode, TrackInfo } from '@/types/track'

export interface AudioEffectsRuntimeStats {
  active: boolean
  cpuLoadPercent: number
  limiterReductionDb: number
  compressorReductionDb: number
  sampleRate: number
  nativeAvailable: boolean
  inactiveReason: string | null
  outputDevice: string
}

/** 后端 get_decoder_capabilities 的结果 */
export interface DecoderCapabilities {
  ffmpeg: { directory: string; avutil: string; avcodec: string; avformat: string } | null
  ffmpegError?: string | null
  codecs: string[]
}
/** local_safety：睡眠定时、失败跳过、自动推进等内部操作，不受一起听的成员控制限制（对齐 Android LOCAL_SAFETY） */
export type PlaybackCommandSource = 'local' | 'local_safety' | 'remote_sync'

export interface SeekCommandSnapshot {
  seq: number
  positionMs: number
  source: PlaybackCommandSource
  requestGeneration: number
  fromPlaybackStart?: boolean
}

/** seek 发出后等待后端位置收敛的目标 */
export interface PendingSeekState {
  targetMs: number
  issuedAt: number
  expiresAt: number
}

export type PlayerSettings = ReturnType<typeof useSettingsStore>

/** player store 各切片共享的核心状态，全部由 store 创建后注入 */
export interface PlayerCoreState {
  settings: PlayerSettings
  isPlaying: Ref<boolean>
  currentTrack: Ref<TrackInfo | null>
  positionMs: Ref<number>
  durationMs: Ref<number>
  queue: Ref<TrackInfo[]>
  /** 队列每次被整个换掉（播放别的列表、清空、房间换队列）+1；手动增删、拖动和恢复上次的队列都不变 */
  queueEpoch: Ref<number>
  queueIndex: Ref<number>
  queueSelectionNeedsPlayback: Ref<boolean>
  /** 顺序播放的下一首相对 queueIndex 的偏移：平时为 1，正在播的歌被移出队列后选中项就是还没播的下一首，为 0 */
  nextQueueOffset: Ref<0 | 1>
  repeatMode: Ref<RepeatMode>
  shuffleEnabled: Ref<boolean>
  shuffleBag: Ref<number[]>
  shuffleHistory: Ref<number[]>
  shuffleFuture: Ref<number[]>
  volume: Ref<number>
  isLoadingAudio: Ref<boolean>
  hasPlaybackSession: Ref<boolean>
}

export type PlayFunction = (
  track: TrackInfo,
  commandSource?: PlaybackCommandSource,
  startPositionMs?: number,
  forceResolve?: boolean,
  allowRememberedPosition?: boolean,
  requestedQueueIndex?: number,
  shuffleNavigation?: boolean,
) => Promise<void>

export type PlaybackControl = (commandSource?: PlaybackCommandSource) => Promise<void>
export interface SeekOptions {
  /** 地址需要换新时是否重新解析并起播；为 false 时只发后端 seek，不会因此开始播放 */
  refreshStream?: boolean
}

export type SeekControl = (ms: number, commandSource?: PlaybackCommandSource, options?: SeekOptions) => Promise<void>
