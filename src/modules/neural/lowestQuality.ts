// 正在播放的歌的最低音质地址，给只需要在后台另听一遍的功能用（对齐 Android SongUrlResolver.lowestQualityUrls）
import type { TrackInfo } from '@/types/track'
import type { BiliVideoSkipTarget } from '@/modules/playback/biliVideoSkip'
import {
  getPlaybackSourceKind, isDirectStreamUrl, resolvePlaybackResult, selectPlaybackCandidate,
  type PlaybackAudioSource, type PlaybackSourceKind, type PlaybackSourceSettings,
} from '@/modules/playback/playbackSource'

const LOWEST_QUALITY: Record<PlaybackSourceKind, string> = {
  netease: 'standard', qq: 'standard', bilibili: 'low', youtube: 'low',
}

export interface PlayingRecording {
  /** 实际放的是哪个平台的音频，换源以后和歌曲自己的平台不同 */
  source?: PlaybackAudioSource
  /** 放的是 B 站视频时，具体是哪一个 */
  biliVideo?: BiliVideoSkipTarget | null
}

/** 换源后要取的是替代的那个视频；认不出是哪份录音时为空，因为可能是另一个版本 */
function playingTrack(track: TrackInfo, playing: PlayingRecording): TrackInfo | null {
  const kind = getPlaybackSourceKind(track)
  if (!kind || !playing.source) return null
  if (kind === playing.source) return track
  if (playing.source !== 'bilibili' || !playing.biliVideo) return null
  const { bvid, cid } = playing.biliVideo
  return {
    ...track, id: `bilibili:${bvid}`, album: `Bilibili|${cid}|${bvid}`, source: 'bilibili', audioUrl: '', syncPayload: undefined,
  }
}

/** 按顺序试的地址。只有试听片段、分段流或一起听转来的直链时为空 */
export async function lowestQualityUrls(
  track: TrackInfo,
  playing: PlayingRecording,
  settings: PlaybackSourceSettings,
): Promise<string[]> {
  const target = playingTrack(track, playing)
  const kind = target && getPlaybackSourceKind(target)
  if (!target || !kind) return []
  const result = await resolvePlaybackResult(target, settings, {
    qualityOverride: LOWEST_QUALITY[kind], allowFallback: false, retryCount: 1,
  })
  if (result.type !== 'success' || result.isPreview) return []
  return [...new Set([result.url, ...result.candidateUrls])]
    .filter((url, index) => isDirectStreamUrl(url) && selectPlaybackCandidate(result, index).streamType !== 'hls')
}
