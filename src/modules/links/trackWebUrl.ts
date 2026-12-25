// 歌曲在平台网页上的地址，分享时附在后面
import { resolveBiliVideoSkipBvid, resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import type { TrackInfo } from '@/types/track'

function bilibiliVideo(track: TrackInfo): string {
  const { audioId, audio_id: older } = track.syncPayload ?? {}
  return resolveBiliVideoSkipBvid(track) || String(audioId ?? older ?? track.id.replace(/^bilibili:/i, '')).split(':')[0]
}

function bilibiliUrl(track: TrackInfo): string {
  const video = bilibiliVideo(track)
  if (!video) return ''
  const cid = resolveBiliVideoSkipCid(track)
  return `https://www.bilibili.com/video/${/^\d+$/.test(video) ? `av${video}` : video}${cid ? `?cid=${cid}` : ''}`
}

/** 没有网页的歌给空字符串 */
export function trackWebUrl(track: TrackInfo): string {
  const [platform] = track.id.split(':')
  const id = track.id.slice(platform.length + 1)
  if (platform === 'netease') return `https://music.163.com/song?id=${id}`
  if (platform === 'youtube') return `https://music.youtube.com/watch?v=${id}`
  return platform === 'bilibili' ? bilibiliUrl(track) : ''
}
