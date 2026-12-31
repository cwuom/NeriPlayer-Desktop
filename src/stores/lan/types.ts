/**
 * 局域网一起听的界面状态，字段名沿用 Android LAN 协议 v9 的线格式（clientId、username、isAdmin 等），
 * 后端直接把房间快照转发过来，前端不再二次改名
 */
import type { ListenTogetherTrack } from '@/stores/listenTogether/protocol'

export type LanPhase = 'IDLE' | 'CONNECTING' | 'SYNCING' | 'CONNECTED' | 'RECONNECTING'

export interface LanPermissions {
  playPause: boolean
  /** 同时控制切歌、拖动进度、队列编辑与播放模式 */
  seek: boolean
  volume: boolean
}

export interface LanMember {
  clientId: string
  username: string
  isAdmin?: boolean
  rtt?: number
  volume?: number
  ready?: boolean
  outputReady?: boolean
  receivedBytes?: number
  totalBytes?: number
}

export interface LanPlayback {
  track?: ListenTogetherTrack | null
  positionSeconds?: number
  playing?: boolean
  executeAtMs?: number
  revision?: number
  preparing?: boolean
  playAfterPreparation?: boolean
}

export interface LanQueueEntry {
  id: string
  track: ListenTogetherTrack
}

export interface LanQueueState {
  revision?: number
  entries?: LanQueueEntry[]
  currentId?: string | null
  repeatMode?: number
  shuffleEnabled?: boolean
  /** 主控能一次收下很多首歌；旧版主控没有这一项，只能一首一首地交 */
  acceptsBatch?: boolean
}

export interface LanRoom {
  id: string
  name: string
  members?: LanMember[]
  permissions?: Partial<LanPermissions>
  volume?: number
  playback?: LanPlayback
  queue?: LanQueueState | null
}

export interface LanLyricWord {
  startTimeMs: number
  endTimeMs: number
  charCount: number
}

export interface LanLyricLine {
  text: string
  startTimeMs: number
  endTimeMs: number
  words?: LanLyricWord[] | null
  translation?: string | null
}

/** 主控共享的曲目展示信息；封面已由后端下载到本机缓存 */
export interface LanPresentation {
  trackKey: string
  name: string
  artist: string
  album: string
  lyricOffsetMs?: number
  lyrics?: LanLyricLine[]
  translations?: LanLyricLine[]
  romanized?: LanLyricLine[]
  coverPath?: string | null
}

export interface LanUiState {
  phase: LanPhase
  room: LanRoom | null
  selfId: string | null
  hosting: boolean
  address: string
  port: number
  synced: boolean
  rttMs: number
  nudgeMs: number
  error: string | null
  preparing: boolean
  receivedBytes: number
  totalBytes: number
  audioSuspended: boolean
  pendingPlayback: boolean | null
  /** 当前驱动播放引擎的请求代际，播放器据此接收位置事件 */
  engineGeneration: number | null
  /** 本机输出是否正在按房间计划出声 */
  outputPlaying: boolean
}

export interface LanNearbyRoom {
  key: string
  name: string
  address: string
  port: number
}

/** 主控需要为某首歌准备音源：前端解析后回传给后端发布 */
export interface LanHostSourceRequest {
  /** 后端为这次请求分配的编号，跨会话唯一；回复只带它，旧房间的迟到结果会被后端丢弃 */
  request: number
  generation: number
  track: ListenTogetherTrack
}

export type LanPublishedSource =
  | { kind: 'file'; path: string; mimeType?: string | null }
  | { kind: 'url'; url: string; mimeType?: string | null; qualityKey?: string | null }

export interface LanQueueEdit {
  type: 'REPLACE' | 'SELECT' | 'STEP' | 'REPLACE_CURRENT' | 'INSERT' | 'MOVE' | 'REMOVE' | 'REORDER' | 'MODE'
  baseRevision?: number
  targetId?: string | null
  anchorId?: string | null
  ids?: string[]
  tracks?: ListenTogetherTrack[]
  currentIndex?: number | null
  placement?: 'next' | 'previous' | 'next_force' | 'end' | 'prepend' | 'before' | 'after' | null
  repeatMode?: number | null
  shuffleEnabled?: boolean | null
}

export type LanPlaybackIntent = 'TOGGLE' | 'PLAY_PAUSE' | 'PAUSE' | 'SEEK' | 'NEXT' | 'STEP'

export const LAN_NICKNAME_MAX_LENGTH = 24
export const LAN_NUDGE_LIMIT_MS = 2000

export const EMPTY_LAN_STATE: LanUiState = {
  phase: 'IDLE',
  room: null,
  selfId: null,
  hosting: false,
  address: '',
  port: 0,
  synced: false,
  rttMs: 0,
  nudgeMs: 0,
  error: null,
  preparing: false,
  receivedBytes: 0,
  totalBytes: 0,
  audioSuspended: false,
  pendingPlayback: null,
  engineGeneration: null,
  outputPlaying: false,
}
