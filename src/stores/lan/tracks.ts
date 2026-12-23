import { buildStableKey, ltTrackToTrackInfo, trackInfoToLtTrack } from '@/stores/listenTogether/mapper'
import type { ListenTogetherTrack } from '@/stores/listenTogether/protocol'
import type { RepeatMode, TrackInfo } from '@/types/track'

// 与 Android LanRoomPolicy 的频道白名单一致：QQ 音乐在 Android 上没有对应来源，不能进入房间
const LAN_CHANNELS = new Set(['netease', 'bilibili', 'youtubeMusic', 'local', 'subsonic'])

async function sha256Hex(text: string): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))
  return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')
}

const clip = (text: string | undefined) => (text || '').slice(0, 512)

/** 本地文件和 Subsonic 曲目只有主控本机能读到，成员无法替房间提供 */
export function isPrivateChannel(channelId: string): boolean {
  return channelId === 'local' || channelId === 'subsonic'
}

/** 主控把本地文件整份发布给房间，其余来源解析直链后中继 */
export function isLocalFile(track: TrackInfo): boolean {
  return (track.source === 'local' || track.id.startsWith('local:')) && !!track.audioUrl
}

const REPEAT_FROM_WIRE: RepeatMode[] = ['off', 'one', 'all']
export const REPEAT_TO_WIRE: Record<RepeatMode, number> = { off: 0, one: 1, all: 2 }

/** 房间队列的播放模式；还没收到队列快照时按顺序播放 */
export function fromWireModes(queue?: { repeatMode?: number, shuffleEnabled?: boolean } | null) {
  return {
    repeat: REPEAT_FROM_WIRE[queue?.repeatMode ?? 0] ?? 'off',
    shuffle: queue?.shuffleEnabled ?? false,
  }
}

async function sharedAudioId(track: TrackInfo, mapped: ListenTogetherTrack): Promise<string> {
  if (mapped.channelId === 'local') return sha256Hex(`local:${track.id}`)
  if (mapped.channelId === 'subsonic') return sha256Hex(mapped.audioId)
  return mapped.audioId
}

/**
 * 本机曲目 -> 房间曲目：去掉直链和本地路径。本地曲目和服务器歌曲的标识换成摘要，
 * 文件路径、服务器配置编号只留在主控本机（与 Android 只共享媒体描述符一致）
 */
export async function toLanTrack(track: TrackInfo): Promise<ListenTogetherTrack | null> {
  const mapped = trackInfoToLtTrack(track)
  if (!LAN_CHANNELS.has(mapped.channelId)) return null
  const audioId = await sharedAudioId(track, mapped)
  if (!audioId || audioId.length > 256) return null
  return {
    stableKey: buildStableKey(mapped.channelId, audioId, mapped.subAudioId, mapped.playlistContextId),
    channelId: mapped.channelId,
    audioId,
    subAudioId: mapped.subAudioId,
    playlistContextId: mapped.playlistContextId,
    name: clip(mapped.name),
    artist: clip(mapped.artist),
    album: mapped.album ? clip(mapped.album) : undefined,
    durationMs: Math.max(0, Math.round(mapped.durationMs || 0)),
    coverUrl: isPrivateChannel(mapped.channelId) ? undefined : mapped.coverUrl,
  }
}

export interface LanQueueMapping {
  tracks: ListenTogetherTrack[]
  currentIndex: number
  /** 房间曲目标识 -> 本机原始条目，主控据此找回路径和完整信息 */
  sources: Map<string, TrackInfo>
}

/** 把本机队列映射成房间队列，跳过房间不支持的曲目；currentIndex 指向映射后的位置，未保留时为 -1 */
export async function toLanQueue(
  items: readonly TrackInfo[],
  index: number,
  accept: (track: ListenTogetherTrack) => boolean,
): Promise<LanQueueMapping> {
  const result: LanQueueMapping = { tracks: [], currentIndex: -1, sources: new Map() }
  for (const [position, item] of items.entries()) {
    const track = await toLanTrack(item)
    if (!track || !accept(track)) continue
    if (position === index) result.currentIndex = result.tracks.length
    result.sources.set(track.stableKey, item)
    result.tracks.push(track)
  }
  return result
}

/** 房间曲目 -> 界面曲目；主控优先用本机原始条目，保留封面、本地路径等只有本机知道的信息 */
export function fromLanTrack(track: ListenTogetherTrack, known?: TrackInfo): TrackInfo {
  if (known) return known
  if (isPrivateChannel(track.channelId)) {
    return {
      id: `lan:${track.stableKey}`,
      title: track.name,
      artist: track.artist,
      album: track.album ?? '',
      durationMs: track.durationMs ?? 0,
      coverUrl: '',
      audioUrl: '',
      source: 'lan',
    }
  }
  return ltTrackToTrackInfo({ ...track, streamUrl: undefined, streamUrls: [] })
}

/**
 * 本机实际的播放顺序。房间把建房时的队列当作排好的顺序逐条往后播，
 * 随机模式下要按这个顺序上传，否则房间显示随机却按原顺序播，关闭循环时还会提前停下
 */
export function inPlaybackOrder(
  queue: readonly TrackInfo[], queueIndex: number, order: readonly number[], orderIndex: number,
): { tracks: TrackInfo[], index: number } {
  if (order.length !== queue.length) return { tracks: [...queue], index: queueIndex }
  return { tracks: order.map(index => queue[index]), index: orderIndex }
}
