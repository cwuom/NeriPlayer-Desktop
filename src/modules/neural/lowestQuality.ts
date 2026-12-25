// 正在播放的是哪份录音，以及它的最低音质地址，给只需要在后台另听一遍的功能用（对齐 Android SongUrlResolver.lowestQualityUrls）
import type { TrackInfo } from '@/types/track'
import type { BiliVideoSkipTarget } from '@/modules/playback/biliVideoSkip'
import {
  canonicalizePlaybackTrack, getPlaybackSourceKind, isDirectStreamUrl, resolvePlaybackResult, selectPlaybackCandidate,
  undecodableCodec, type PlaybackAudioSource, type PlaybackResolution, type PlaybackSourceKind, type PlaybackSourceSettings,
  type ResolvedPlaybackSource,
} from '@/modules/playback/playbackSource'

const LOWEST_QUALITY: Record<PlaybackSourceKind, string> = {
  netease: 'standard', qq: 'standard', bilibili: 'low', youtube: 'low',
  // 自建服务器只取原文件，没有别的音质；原文件码率本来就低时才会用上
  subsonic: 'raw',
  mod: 'standard',
}
/** 候选地址里混着高音质的，码率不超过这么多，或者和最低的那个差不多才要 */
const LOW_BITRATE_KBPS = 100
const SIMILAR_BITRATE = 1.25
/** 各平台的最低音质都不超过这么多。只有更高的说明没有低音质，不值得再下一份 */
const HIGHEST_BITRATE_KBPS = 200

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

/** 同一份录音不论音质都一样；本地文件，或者认不出是哪份录音时为空 */
export function recordingId(track: TrackInfo, playing: PlayingRecording): string | null {
  if (playing.source === 'bilibili') {
    return playing.biliVideo ? `bilibili:${playing.biliVideo.bvid}:${playing.biliVideo.cid}` : null
  }
  const target = playingTrack(track, playing)
  return target && canonicalizePlaybackTrack(target).id
}

export interface LowestQualityOptions {
  /** 上次给的地址都取不到，重新解析 */
  refresh?: boolean
  /** 还要不要；不要了就不再往下解析 */
  isWanted?: () => boolean
}

const bitrateOf = (source: ResolvedPlaybackSource) => source.audioInfo?.bitrateKbps ?? 0

/** 能整个下载、也解得了的地址，去掉候选里音质高的和带画面的 */
function lowQualityOnly(result: ResolvedPlaybackSource): string[] {
  if (result.isPreview) return []
  // 音乐服务器给的是原文件，没登记码率时可能是很大的无损文件；其他来源要的就是最低档，不用再确认
  if (result.source === 'subsonic' && !bitrateOf(result)) return []
  const candidates = [...new Set([result.url, ...result.candidateUrls])]
    .map((url, index) => ({ url, candidate: selectPlaybackCandidate(result, index) }))
    .filter(({ url, candidate }) => isDirectStreamUrl(url) && candidate.streamType !== 'hls'
      && !undecodableCodec(candidate.codec) && !candidate.mimeType?.startsWith('video/'))
    .map(({ url, candidate }) => ({ url, bitrate: bitrateOf(candidate) }))
    .filter(({ bitrate }) => bitrate <= HIGHEST_BITRATE_KBPS)
  const lowest = Math.min(...candidates.map(({ bitrate }) => bitrate).filter(bitrate => bitrate > 0))
  // 都不知道码率时，最低的是 Infinity，全都要
  const limit = Math.max(LOW_BITRATE_KBPS, lowest * SIMILAR_BITRATE)
  return candidates.filter(({ bitrate }) => bitrate <= limit).map(({ url }) => url)
}

/** 要登录，或者平台明确不给：过一会儿再试也一样 */
function isRefused(result: PlaybackResolution): boolean {
  return result.type === 'requires_login' || (result.type === 'failure' && result.failureKind === 'definitive')
}

/** 按顺序试的地址。只有试听片段、分段流或一起听转来的直链时为空；这次没解析出来、过一会儿也许可以时是 null */
export async function lowestQualityUrls(
  track: TrackInfo,
  playing: PlayingRecording,
  settings: PlaybackSourceSettings,
  { refresh = false, isWanted = () => true }: LowestQualityOptions = {},
): Promise<string[] | null> {
  const target = playingTrack(track, playing)
  const kind = target && getPlaybackSourceKind(target)
  if (!target || !kind) return []
  const result = await resolvePlaybackResult(target, settings, {
    qualityOverride: LOWEST_QUALITY[kind], allowFallback: false, retryCount: 1, forceRefresh: refresh,
    // 播放器也在等同一个结果时不能停
    shouldContinue: retained => retained || isWanted(),
  })
  if (result.type === 'success') return lowQualityOnly(result)
  return isRefused(result) ? [] : null
}
