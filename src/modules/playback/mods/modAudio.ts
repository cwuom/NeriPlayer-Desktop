// 播放层和模组之间的接口。真正去问模组的代码在 `@/stores/mods/streams`，没有接上时这里什么也不做
import type { TrackInfo } from '@/types/track'
import { ModFailure } from '@/modules/mods/failure'
import { SongRefused, type ModPreview } from '@/modules/mods/source/answers'
import { NoAddress, PlaylistOnly, type ModStream, type RejectedUrl } from '@/modules/mods/source/stream'
import { PlaybackFailure, type PlaybackLimit } from '../playbackFailure'
import type {
  PlaybackAudioInfo, PlaybackResolution, PlaybackSourceSettings, ResolvedPlaybackSource,
} from '../playbackSource'

/** 为什么来要播放地址：现在要放、提前取下一首、原来的地址不能用了、下载 */
export type ModUrlReason = 'play' | 'next' | 'refresh' | 'download'
export interface ModUrlRequest { reason: ModUrlReason, rejected: RejectedUrl | null }
export type ModRecovery = 'retry' | 'skip' | 'stop'
export type ModLimitAnswer = 'play' | 'skip' | 'stop'
/** 一首歌为什么放不了：要登录、没有地址、有地址但是读不出来 */
export type ModFailureKind = 'login' | 'unavailable' | 'playback'

export interface ModAudioPort {
  resolve(track: TrackInfo, quality: string, request: ModUrlRequest): Promise<ModStream>
  /** 模组歌曲用哪一档。`general` 是应用设置里的 */
  qualityFor(track: TrackInfo, general: string, download: boolean): string
  /** 除了 `quality` 以外还可能存过的档位 */
  otherQualities(track: TrackInfo, quality: string): string[]
  /** 播放页上显示的音质名字和能换的档位 */
  describeQuality(track: TrackInfo, key: string): Pick<PlaybackAudioInfo, 'sourceName' | 'qualityLabel' | 'qualityOptions'> | null
  /** 能不能换掉平台给的音源。`unavailable` 说明平台自己放不了 */
  canReplace(track: TrackInfo, unavailable: boolean): boolean
  /** 要哪一档看这首歌所在的平台，不一定是网易云那一项 */
  replace(track: TrackInfo, settings: PlaybackSourceSettings, unavailable: boolean): Promise<ModStream | null>
  /** 模组装上、停用、换了账号之后会变，原来取到的地址不再算数 */
  revision(): string
  /** 开始放一首歌以前问一次用什么音质，一直用到下一首 */
  chooseQuality(track: TrackInfo, settings: PlaybackSourceSettings): Promise<void>
  chosenSettings(track: TrackInfo, settings: PlaybackSourceSettings): PlaybackSourceSettings
  /** 用户自己换了音质，就听用户的 */
  forgetQuality(): void
  /** 只有试听或者放不了时怎么办，没有模组过问时马上返回 null */
  limited(track: TrackInfo, limit: PlaybackLimit): Promise<ModLimitAnswer | null>
  recover(track: TrackInfo, reason: ModFailureKind, attempt: number): Promise<ModRecovery | null>
}

let port: ModAudioPort | null = null

export function setModAudioPort(value: ModAudioPort | null): void {
  port = value
}

export const modAudio = (): ModAudioPort | null => port

/** 歌曲所属的模组没有安装，或者被停用、收回了音源权限 */
export class SourceGone extends Error {
  constructor() {
    super('mod is not available')
    this.name = 'SourceGone'
  }
}

function refusal(error: SongRefused): PlaybackFailure {
  const limit: PlaybackLimit = { kind: 'refused', reason: error.reason, message: error.userMessage, preview: null }
  const reason = error.action?.login ? 'mod_sign_in' : 'mod_refused'
  return new PlaybackFailure(reason, error.userMessage ?? '', 'definitive', { limit, action: error.action })
}

/** 模组说得出原因的不用再试；卡住时每试一次都要等很久，只再试一次 */
export function modPlaybackFailure(error: unknown): PlaybackFailure {
  if (error instanceof PlaybackFailure) return error
  if (error instanceof SongRefused) return refusal(error)
  const message = error instanceof Error ? error.message : String(error)
  if (error instanceof SourceGone) return new PlaybackFailure('mod_unavailable', message, 'definitive')
  if (error instanceof PlaylistOnly) return new PlaybackFailure('mod_playlist', message, 'definitive')
  if (error instanceof NoAddress) return new PlaybackFailure('no_play_url', message, 'unconfirmed')
  if (error instanceof ModFailure && error.code === 'network') return new PlaybackFailure('mod_network', message, 'transient')
  return new PlaybackFailure('mod_failed', message, 'unconfirmed')
}

const given = <T>(value: T | null): T | undefined => value ?? undefined

const qualityOption = ({ key, title, detail }: ModStream['choices'][number]) => ({
  key, label: title ?? key, ...(detail ? { detail } : {}),
})

function audioInfoOf(stream: ModStream): PlaybackAudioInfo {
  const { codec, bitrateKbps, sampleRateHz, bitDepth } = stream.format
  return {
    source: 'mod',
    sourceName: stream.sourceName,
    qualityKey: stream.quality,
    qualityLabel: stream.qualityTitle ?? stream.quality,
    qualityOptions: stream.choices.length ? stream.choices.map(qualityOption) : undefined,
    codecLabel: given(codec),
    mimeType: given(stream.mimeType),
    bitrateKbps: given(bitrateKbps),
    sampleRateHz: given(sampleRateHz),
    bitDepth: given(bitDepth),
  }
}

const limitOf = (preview: ModPreview, notice: string | null): PlaybackLimit =>
  ({ kind: 'preview', reason: null, message: notice, preview })

export function modPlaybackSource(stream: ModStream): ResolvedPlaybackSource {
  const { preview, file } = stream
  return {
    type: 'success',
    url: stream.urls[0],
    candidateUrls: stream.urls.slice(1),
    // 试听的时长不是这首歌的时长
    durationMs: preview ? undefined : stream.durationMs || undefined,
    mimeType: given(stream.mimeType),
    expectedContentLength: given(file.size),
    expectedContentMd5: given(file.md5),
    isPreview: !!preview,
    limit: preview ? limitOf(preview, stream.notice) : undefined,
    notice: stream.notice || stream.action ? { text: stream.notice, action: stream.action } : undefined,
    expiresInMs: given(file.expiresInMs),
    audioInfo: audioInfoOf(stream),
    cacheKey: stream.cacheKey,
    source: 'mod',
    qualityKey: stream.quality,
    bitrate: given(stream.format.bitrateKbps),
    codec: given(stream.format.codec),
    format: given(stream.mimeType),
  }
}

const rejected = new Map<string, RejectedUrl>()
const MAX_REJECTED = 16

/** 刚才放不出来的那个地址，下一次要地址时告诉模组 */
export function rejectModStream(track: TrackInfo, url: string, error: unknown): void {
  const status = /\bHTTP\s+(\d{3})\b/i.exec(error instanceof Error ? error.message : String(error))?.[1]
  rejected.delete(track.id)
  rejected.set(track.id, { url, status: status ? Number(status) : null })
  if (rejected.size > MAX_REJECTED) rejected.delete(rejected.keys().next().value as string)
}

function takeRejected(track: TrackInfo): RejectedUrl | null {
  const url = rejected.get(track.id) ?? null
  rejected.delete(track.id)
  return url
}

/** 模组自己的歌 */
export async function resolveModSong(track: TrackInfo, quality: string, reason: ModUrlReason): Promise<ResolvedPlaybackSource> {
  try {
    if (!port) throw new SourceGone()
    return modPlaybackSource(await port.resolve(track, quality, { reason, rejected: takeRejected(track) }))
  } catch (error) {
    throw modPlaybackFailure(error)
  }
}

export const modQualityFor = (track: TrackInfo, settings: PlaybackSourceSettings): string => {
  const general = settings.modQuality ?? settings.neteaseQuality
  return settings.modQuality ?? port?.qualityFor(track, general, !!settings.downloading) ?? general
}

/** 不管平台自己放不放得了，都要先问模组 */
export const modsGoFirst = (track: TrackInfo): boolean => port?.canReplace(track, false) ?? false

/** 内存里取到的地址按这个区分；和模组没有关系的歌是空的，键也就和以前一样 */
export const modRevisionFor = (track: TrackInfo): string =>
  port && (track.id.startsWith('mod:') || port.canReplace(track, true)) ? port.revision() : ''

/** 出错和没有找到一样，平台自己的结果照常用 */
async function replacement(track: TrackInfo, settings: PlaybackSourceSettings, unavailable: boolean): Promise<ResolvedPlaybackSource | null> {
  if (!port?.canReplace(track, unavailable)) return null
  const stream = await port.replace(track, settings, unavailable).catch(() => null)
  return stream && modPlaybackSource(stream)
}

export interface ModRescue {
  settings: PlaybackSourceSettings
  /** 下载只要整首歌 */
  whole: boolean
  /** 平台试过以前要不要先问 */
  first?: boolean
  /** 这次请求还要不要 */
  isActive: () => boolean
}

/** 平台放不了时问模组，一次请求里不管经过几个地方都只问一遍 */
export function modRescue(track: TrackInfo, { settings, whole, isActive }: ModRescue): () => Promise<ResolvedPlaybackSource | null> {
  let asked: Promise<ResolvedPlaybackSource | null> | null = null
  return () => {
    if (!isActive()) return Promise.resolve(null)
    asked ??= replacement(track, settings, true).then(found => (whole && found?.isPreview ? null : found))
    return asked
  }
}

/** 用户让模组优先时先问它；平台自己的重试都用完还放不了再问一次，模组也没有时交出平台的错误 */
export async function withModReplacement(
  track: TrackInfo, options: ModRescue & { rescue: () => Promise<ResolvedPlaybackSource | null> },
  platform: () => Promise<PlaybackResolution>,
): Promise<PlaybackResolution> {
  const first = options.first === false ? null : await replacement(track, options.settings, false)
  if (first && !(options.whole && first.isPreview)) return first
  const result = await platform()
  if (result.type !== 'failure' && result.type !== 'requires_login') return result
  return await options.rescue() ?? result
}
