import { buildStableKey, ltTrackToTrackInfo, trackInfoToLtTrack } from '@/stores/listenTogether/mapper'
import type { ListenTogetherTrack } from '@/stores/listenTogether/protocol'
import type { TrackInfo } from '@/types/track'

// 与 Android LanRoomPolicy 的频道白名单一致：QQ 音乐在 Android 上没有对应来源，不能进入房间
const LAN_CHANNELS = new Set(['netease', 'bilibili', 'youtubeMusic', 'local', 'subsonic'])

async function sha256Hex(text: string): Promise<string> {
  const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text))
  return Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join('')
}

/**
 * 本机曲目 -> 房间曲目：去掉直链和本地路径。本地曲目的标识换成摘要，
 * 文件路径只留在主控本机（与 Android 只共享媒体描述符一致）
 */
export async function toLanTrack(track: TrackInfo): Promise<ListenTogetherTrack | null> {
  const mapped = trackInfoToLtTrack(track)
  if (!LAN_CHANNELS.has(mapped.channelId)) return null
  let { audioId } = mapped
  if (mapped.channelId === 'local') audioId = await sha256Hex(`local:${track.id}`)
  if (!audioId || audioId.length > 256) return null
  const stableKey = buildStableKey(mapped.channelId, audioId, mapped.subAudioId, mapped.playlistContextId)
  return {
    stableKey,
    channelId: mapped.channelId,
    audioId,
    subAudioId: mapped.subAudioId,
    playlistContextId: mapped.playlistContextId,
    name: (mapped.name || '').slice(0, 512),
    artist: (mapped.artist || '').slice(0, 512),
    album: mapped.album ? mapped.album.slice(0, 512) : undefined,
    durationMs: Math.max(0, Math.round(mapped.durationMs || 0)),
    coverUrl: mapped.channelId === 'local' ? undefined : mapped.coverUrl,
  }
}

/** 房间曲目 -> 界面曲目；主控优先用本机原始条目，保留封面、本地路径等只有本机知道的信息 */
export function fromLanTrack(track: ListenTogetherTrack, known?: TrackInfo): TrackInfo {
  if (known) return known
  if (track.channelId === 'local' || track.channelId === 'subsonic') {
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
