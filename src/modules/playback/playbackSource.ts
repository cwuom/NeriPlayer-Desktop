import { invoke } from '@tauri-apps/api/core'
import type { TrackInfo } from '@/types/track'
import { fetchServerAudioSource } from '@/modules/server/audioSource'
import { isTransientServerError, serverErrorCode } from '@/modules/server/errors'
import type { ResolvedBiliVideoTarget } from './biliVideoSkip'
import { trustedInboundStreamUrls } from './streamTrust'
import { modSongCacheKey } from '@/modules/mods/source/cacheKey'
import { isModTrack } from '@/modules/mods/songRef'
import {
  modAudio, modQualityFor, modRescue, modRevisionFor, resolveModSong, withModReplacement, type ModUrlReason,
} from './mods/modAudio'
import {
  BILI_VIDEO_INFO_UNAVAILABLE,
  isRetryablePlaybackFailure,
  PlaybackFailure,
  poTokenUnavailableCode,
  retrySongUrlResolution,
  SONG_URL_RETRY_COUNT,
  type PlaybackFailureDetails,
  type PlaybackFailureKind,
  type PlaybackFailureReason,
  type PlaybackLimit,
} from './playbackFailure'
import type { ModAction } from '@/modules/mods/source/answers'

export type PlaybackSourceKind = 'netease' | 'qq' | 'bilibili' | 'youtube' | 'subsonic' | 'mod'
export type PlaybackAudioSource = PlaybackSourceKind | 'local'

export interface PlaybackSourceSettings {
  neteaseQuality: string
  qqMusicQuality: string
  biliQuality: string
  youtubeQuality: string
  youtubePlaybackSource?: string
  neteaseAutoSourceSwitch?: boolean
  neteaseLocalSourceFallback?: boolean
  /** 模组歌曲这一次指定的档位，优先于用户在模组里选的 */
  modQuality?: string
  /** 模组歌曲用下载时的音质 */
  downloading?: boolean
}

export interface PlaybackQualityOption {
  key: string
  label: string
  detail?: string
}

export interface PlaybackAudioInfo {
  source: PlaybackAudioSource
  /** 模组的名字。内置平台的歌也可能由模组换了音源 */
  sourceName?: string
  qualityKey?: string
  qualityLabel?: string
  qualityOptions?: PlaybackQualityOption[]
  codecLabel?: string
  mimeType?: string
  bitrateKbps?: number
  sampleRateHz?: number
  bitDepth?: number
  channelCount?: number
  specLabel?: string
}

export interface ResolvedPlaybackSource {
  type: 'success'
  url: string
  candidateUrls: string[]
  candidateDetails?: PlaybackCandidateDetails[]
  streamType?: 'direct' | 'hls'
  durationMs?: number
  biliVideoSkipTarget?: ResolvedBiliVideoTarget
  mimeType?: string
  expectedContentLength?: number
  expectedContentMd5?: string
  isPreview?: boolean
  /** 试听的说明，交给管这件事的模组 */
  limit?: PlaybackLimit
  /** 模组随地址说的话，可以带一个按钮 */
  notice?: { text: string | null, action: ModAction | null }
  /** 模组说这个地址还能用多久 */
  expiresInMs?: number
  audioInfo?: PlaybackAudioInfo
  cacheKeyOverride?: string
  cacheKey: string
  source: PlaybackAudioSource
  qualityKey: string

  // 兼容现有播放状态和设置页展示字段
  bitrate?: number
  codec?: string
  format?: string
}

export type PlaybackResolution =
  | ResolvedPlaybackSource
  | { type: 'waiting_for_authoritative_stream' }
  | { type: 'requires_login'; message?: string }
  | { type: 'failure'; message: string; retryable: boolean; reason?: PlaybackFailureReason; failureKind?: PlaybackFailureKind; details?: PlaybackFailureDetails }

export interface PlaybackResolveOptions {
  forceRefresh?: boolean
  avoidDirect?: boolean
  qualityOverride?: string
  requestGeneration?: number
  allowFallback?: boolean
  /** YouTube 优先 m4a 容器（对齐 Android 的下载取流：WebM 写不了标签） */
  preferM4a?: boolean
  /** 前台接管时传 true，按当前播放需求判断，避免清预取误取消正在播放的请求 */
  shouldContinue?: (foreground?: boolean) => boolean
  /** 失败后最多再试几次，默认 SONG_URL_RETRY_COUNT；预取只给 1 次 */
  retryCount?: number
  /** 为什么要地址，只有模组关心。下载时只要整首歌 */
  purpose?: ModUrlReason
  /** 让用户指定优先的模组先来，默认是。换来的音源放不出来时不再先问它 */
  modsFirst?: boolean
  /** 平台放不了时问模组，由解析器放进来 */
  rescue?: () => Promise<ResolvedPlaybackSource | null>
}

export interface PlaybackCacheWriteOptions {
  cacheKey?: string
  expectedContentLength?: number
  expectedContentMd5?: string
}

export interface PlaybackCacheReadCandidate {
  cacheKey: string
  source: PlaybackSourceKind
  qualityKey: string
}

export interface PlaybackSourceAdapter {
  kind: PlaybackSourceKind
  matches(track: TrackInfo): boolean
  qualityKey(settings: PlaybackSourceSettings, track: TrackInfo): string
  resolve(
    track: TrackInfo,
    settings: PlaybackSourceSettings,
    options: PlaybackResolveOptions,
  ): Promise<ResolvedPlaybackSource | null>
}

const REMOTE_SOURCE_KINDS: PlaybackSourceKind[] = [
  'netease',
  'qq',
  'bilibili',
  'youtube',
  'subsonic',
  'mod',
]

const NETEASE_QUALITY_FALLBACK_ORDER = [
  'jymaster',
  'sky',
  'jyeffect',
  'hires',
  'lossless',
  'exhigh',
  'higher',
  'standard',
]

const NETEASE_QUALITY_OPTIONS = NETEASE_QUALITY_FALLBACK_ORDER.map(key => ({
  key,
  label: key,
}))

const YOUTUBE_QUALITY_OPTIONS = ['low', 'medium', 'high', 'very_high']
  .map(key => ({ key, label: key }))

const BILI_QUALITY_OPTION_ORDER = ['dolby', 'hires', 'lossless', 'high', 'medium', 'low']

/** YouTube 的音质档位按实际码率判断（对齐 Android PlaybackAudioQualityPolicy） */
export function youtubeQualityFromBitrate(bitrate?: number | null): string | undefined {
  const kbps = normalizeBitrateKbps(bitrate)
  if (!kbps) return undefined
  if (kbps >= 160) return 'very_high'
  if (kbps >= 128) return 'high'
  if (kbps >= 96) return 'medium'
  return 'low'
}

/** 服务器歌曲只有原文件，没有音质档位 */
const SERVER_QUALITY = 'raw'

const RESOLUTION_TTL_MS = 90_000
const YOUTUBE_RESOLUTION_TTL_MS = 8 * 60_000
const SIGNED_URL_EXPIRY_MARGIN_MS = 90_000
const MOD_URL_EXPIRY_MARGIN_MS = 10_000
const MAX_RESOLUTION_CACHE_ENTRIES = 64

export function playbackResolutionExpiresAt(result: ResolvedPlaybackSource, cachedAt = Date.now(), ttlMs?: number): number {
  const ttl = ttlMs ?? (result.source === 'youtube' ? YOUTUBE_RESOLUTION_TTL_MS : RESOLUTION_TTL_MS)
  let expiresAt = cachedAt + Math.max(0, ttl)
  // 提前一点就当它失效，免得刚好在用的时候断掉
  if (result.expiresInMs) {
    expiresAt = Math.min(expiresAt, cachedAt + result.expiresInMs - Math.min(MOD_URL_EXPIRY_MARGIN_MS, result.expiresInMs / 2))
  }
  if (result.source !== 'youtube') return expiresAt
  for (const url of [result.url, ...result.candidateUrls]) {
    try {
      const parsed = new URL(url)
      const pathExpiry = parsed.pathname.match(/\/expire\/(\d+)(?:\/|$)/)?.[1]
      for (const value of [parsed.searchParams.get('expire'), pathExpiry]) {
        const seconds = Number(value)
        if (Number.isFinite(seconds) && seconds > 0 && Number.isSafeInteger(seconds * 1000)) {
          expiresAt = Math.min(expiresAt, Math.max(cachedAt, seconds * 1000 - SIGNED_URL_EXPIRY_MARGIN_MS))
        }
      }
    } catch { /* 过期判断失败时沿用有界 TTL */ }
  }
  return expiresAt
}

export interface PlaybackCandidateDetails {
  url: string
  qualityKey: string
  cacheKey: string
  audioInfo: PlaybackAudioInfo
  mimeType?: string
  bitrate?: number
  codec?: string
  format?: string
  expectedContentLength?: number
  streamType?: 'direct' | 'hls'
  durationMs?: number
  biliVideoSkipTarget?: ResolvedBiliVideoTarget
}

export function getPlaybackSourceKind(track: TrackInfo): PlaybackSourceKind | null {
  const idPrefix = track.id.split(':', 1)[0]?.toLowerCase()
  if (REMOTE_SOURCE_KINDS.includes(idPrefix as PlaybackSourceKind)) {
    return idPrefix as PlaybackSourceKind
  }

  const source = track.source?.toLowerCase()
  if (source === 'youtube_music') return 'youtube'
  if (REMOTE_SOURCE_KINDS.includes(source as PlaybackSourceKind)) {
    return source as PlaybackSourceKind
  }

  const syncChannel = syncPayloadString(track, 'channelId', 'channel_id')?.toLowerCase()
  if (syncChannel === 'youtube_music' || syncChannel === 'youtubemusic') {
    return 'youtube'
  }
  if (REMOTE_SOURCE_KINDS.includes(syncChannel as PlaybackSourceKind)) {
    return syncChannel as PlaybackSourceKind
  }

  const mediaUri = syncPayloadString(track, 'mediaUri', 'media_uri')
  if (mediaUri?.toLowerCase().startsWith('ytmusic://')) return 'youtube'
  if (!track.audioUrl?.trim() && track.album?.startsWith('Bilibili')) return 'bilibili'
  return null
}

export function getPlaybackSourceAdapter(track: TrackInfo): PlaybackSourceAdapter | null {
  return PLAYBACK_SOURCE_ADAPTERS.find(adapter => adapter.matches(track)) ?? null
}

export function isRemotePlaybackTrack(track: TrackInfo): boolean {
  return getPlaybackSourceAdapter(track) !== null
}

export function canonicalizePlaybackTrack(track: TrackInfo): TrackInfo {
  const kind = getPlaybackSourceKind(track)
  if (!kind) return track
  const sourceId = trackValue(track, kind).trim()
  if (!sourceId) return track

  const cid = kind === 'bilibili' ? bilibiliCid(track) : undefined
  const bvid = kind === 'bilibili' ? track.album?.match(/^Bilibili\|[^|]+\|([^|]+)$/i)?.[1] : undefined
  return {
    ...track,
    id: `${kind}:${sourceId}${cid ? `:${cid}` : ''}`,
    source: kind,
    album: cid ? `Bilibili|${cid}${bvid ? `|${bvid}` : ''}` : track.album,
  }
}

export function isDirectStreamUrl(url?: string | null): boolean {
  return /^https?:\/\//i.test(url?.trim() ?? '')
}

export function buildPlaybackSpecLabel(info: Pick<PlaybackAudioInfo,
  'sampleRateHz' | 'bitDepth' | 'bitrateKbps'>): string | undefined {
  const parts: string[] = []
  if (info.sampleRateHz && info.sampleRateHz > 0) {
    const khz = info.sampleRateHz / 1000
    parts.push(info.sampleRateHz % 1000 === 0
      ? `${khz.toFixed(0)} kHz`
      : `${khz.toFixed(1)} kHz`)
  }
  if (info.bitDepth && info.bitDepth > 0) parts.push(`${info.bitDepth} bit`)
  if (info.bitrateKbps && info.bitrateKbps > 0) {
    parts.push(`${info.bitrateKbps} kbps`)
  }
  return parts.length > 0 ? parts.join(' | ') : undefined
}

export function normalizeBitrateKbps(value?: number | null): number | undefined {
  if (!value || value <= 0) return undefined
  return Math.round(value > 10_000 ? value / 1000 : value)
}

export function playbackCacheKey(
  track: TrackInfo,
  parts: Array<string | number | null | undefined>,
): string {
  const normalizedParts = parts
    .map(part => String(part ?? '').trim().toLowerCase())
    .filter(Boolean)
  return ['v1', track.id, ...normalizedParts].join('|')
}

export function playbackQualityCachePrefix(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
): string | null {
  return playbackCacheReadCandidates(track, settings)[0]?.cacheKey ?? null
}

export function playbackCacheReadCandidates(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
): PlaybackCacheReadCandidate[] {
  // 直链通常来自一起听权威流或临时签名地址，实际音质不受本机设置
  // 控制；禁止读取稳定音质键，避免把其他来源写入的缓存误当成本次直链
  if (isDirectStreamUrl(track.audioUrl)) return []
  const adapter = getPlaybackSourceAdapter(track)
  if (!adapter) return []
  // 对齐 Android：缓存按「首选音质」建键，实际播放的流（含降级、候选）都写在这个键下，
  // 读取也只读这一个键；调高音质后键随之变化，不会继续命中旧的低音质副本
  const qualityKey = preferredCacheQuality(adapter.kind, adapter.qualityKey(settings, track))
  const cacheKey = stablePlaybackCacheKey(track, adapter.kind, qualityKey)
  const keys = adapter.kind === 'youtube' ? [cacheKey, `${cacheKey}-hls`] : [cacheKey]
  return keys.map(key => ({ cacheKey: key, source: adapter.kind, qualityKey }))
}

/** 模组歌曲降过档的文件按真正的音质存着，取不到地址时放它总比放不了好 */
export function modCacheFallbacks(track: TrackInfo, settings: PlaybackSourceSettings): PlaybackCacheReadCandidate[] {
  if (!isModTrack(track)) return []
  return (modAudio()?.otherQualities(track, modQualityFor(track, settings)) ?? [])
    .map(qualityKey => ({ cacheKey: modSongCacheKey(track.id, qualityKey), source: 'mod' as const, qualityKey }))
}

function preferredCacheQuality(kind: PlaybackSourceKind, configured: string): string {
  // 模组自己的档位编号分大小写
  if (kind === 'mod') return configured
  return configured.trim().toLowerCase() || (kind === 'netease' ? 'exhigh' : 'default')
}

function modRevisionSuffix(track: TrackInfo): string {
  const revision = modRevisionFor(track)
  return revision && `|mods:${revision}`
}

export function playbackPrefetchCacheId(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
): string {
  const base = (playbackQualityCachePrefix(track, settings) ?? track.id) + modRevisionSuffix(track)
  const source = getPlaybackSourceKind(track)
  if (source === 'youtube' && settings.youtubePlaybackSource && settings.youtubePlaybackSource !== 'automatic') {
    return `${base}|youtube-source:${settings.youtubePlaybackSource}`
  }
  if (source === 'netease' && (settings.neteaseLocalSourceFallback || settings.neteaseAutoSourceSwitch)) {
    return `${base}|fallback:${Number(!!settings.neteaseLocalSourceFallback)}:${Number(!!settings.neteaseAutoSourceSwitch)}`
  }
  return base
}

export class PlaybackUrlResolver {
  private readonly cache = new Map<string, {
    result: ResolvedPlaybackSource
    expiresAt: number
  }>()
  private readonly inFlight = new Map<string, {
    promise: Promise<PlaybackResolution>
    requestGeneration?: number
    retryCount: number
    isActive: () => boolean
    retain: () => void
  }>()

  constructor(private readonly retryDelay?: (ms: number) => Promise<void>) {}

  async resolve(
    track: TrackInfo,
    settings: PlaybackSourceSettings,
    options: PlaybackResolveOptions = {},
  ): Promise<PlaybackResolution> {
    this.pruneExpiredCache()
    const adapter = getPlaybackSourceAdapter(track)
    if (!adapter) {
      return {
        type: 'failure',
        message: 'No playback source adapter',
        retryable: false,
      }
    }

    const resolvedSettings = settingsWithQualityOverride(
      settings,
      adapter.kind,
      options.qualityOverride,
    )
    const cacheKey = playbackPrefetchCacheId(track, resolvedSettings)
      + (options.avoidDirect ? '|hls' : '') + (options.allowFallback === false ? '|original' : '')
      + (options.preferM4a ? '|m4a' : '')
    if (options.forceRefresh) this.cache.delete(cacheKey)
    const retryCount = options.retryCount ?? SONG_URL_RETRY_COUNT

    if (!options.forceRefresh && !options.avoidDirect && isDirectStreamUrl(track.audioUrl)) {
      const directUrl = track.audioUrl.trim()
      const candidates = trustedDirectStreamCandidates(track, adapter.kind, directUrl)
      const qualityKey = adapter.qualityKey(resolvedSettings, track)
      const audioInfo = createAudioInfo(adapter.kind, qualityKey)
      return createSuccess(track, adapter.kind, resolvedSettings, {
        url: directUrl,
        streamType: sharedStreamType(adapter.kind, directUrl),
        candidateUrls: candidates,
        candidateDetails: candidates.map(url => ({
          url, streamType: sharedStreamType(adapter.kind, url), qualityKey,
          cacheKey: `${cacheKey}|direct`, audioInfo,
        })),
        qualityKey,
        // 直链/一起听 streamUrl 的实际音质未知，不进入本地持久缓存
        cacheKey: `${cacheKey}|direct`,
        isPreview: true,
        audioInfo,
      })
    }

    // 接管的预取失败后要按本次请求的预算重新解析，期间别的请求可能已缓存结果或接着解析，所以回头再查一遍
    while (!options.forceRefresh) {
      const cached = this.cache.get(cacheKey)
      if (cached) {
        if (cached.expiresAt > Date.now()) return cached.result
        this.cache.delete(cacheKey)
      }
      // 未作废的无代际预取可以被前台接管，避免切歌时重复完整的换源搜索；
      // 带代际的请求只能共享同一代际，旧代际的请求随时会被后端作废
      const existing = this.inFlight.get(cacheKey)
      if (!existing?.isActive() || (existing.requestGeneration !== undefined && existing.requestGeneration !== options.requestGeneration)) break
      if (!options.shouldContinue) existing.retain()
      const joined = await existing.promise
      if (existing.retryCount >= retryCount || joined.type !== 'failure') return joined
      // 预取只给了 1 次重试：只沿用它确认的服务端拒绝，其余失败重新解析（对齐 Android consume）。
      // 换账号会 clear、换源开关会换键，前提变了的预取已作废成 superseded，到这里的拒绝仍然成立
      if (joined.failureKind === 'definitive') {
        // 预取查过本地之后扫描可能刚补上文件，交出拒绝前再查一次本地匹配
        const local = adapter.kind === 'netease' && options.allowFallback !== false
          ? await resolveNeteaseLocalFallback(track, resolvedSettings, options).catch(() => null)
          : null
        return local ?? joined
      }
      if (!isRetryablePlaybackFailure(joined)) return joined
    }

    let retained = !options.shouldContinue
    const isActive = () => this.inFlight.get(cacheKey)?.promise === pending
      && options.shouldContinue?.(retained) !== false
    const mods = { settings: resolvedSettings, whole: options.purpose === 'download', first: options.modsFirst !== false, isActive }
    const rescue = asksMods(track, adapter.kind, options) ? modRescue(track, mods) : undefined
    const attempt = (): Promise<PlaybackResolution> => adapter.resolve(track, resolvedSettings, {
      ...options, shouldContinue: isActive, rescue,
    })
      .then((result): PlaybackResolution => result ?? {
        type: 'failure',
        reason: 'no_play_url',
        message: 'No playable stream returned',
        retryable: true,
      })
      .catch(error => classifyPlaybackError(error))
    // 重试整体留在同一个 in-flight 条目里：并发请求共享结果，缓存被清空或强制刷新取代后停止
    const platform = () => retrySongUrlResolution(attempt, { retryCount, delay: this.retryDelay, shouldContinue: isActive })
    const pending: Promise<PlaybackResolution> = Promise.resolve()
      .then(() => (rescue ? withModReplacement(track, { ...mods, rescue }, platform) : platform()))
      .then(result => {
        if (result.type === 'success' && isActive()) {
          if (!this.cache.has(cacheKey) && this.cache.size >= MAX_RESOLUTION_CACHE_ENTRIES) {
            const oldest = this.cache.keys().next().value
            if (oldest !== undefined) this.cache.delete(oldest)
          }
          this.cache.delete(cacheKey)
          this.cache.set(cacheKey, {
            result,
            expiresAt: playbackResolutionExpiresAt(result),
          })
        }
        return result
      })
      .finally(() => {
        if (this.inFlight.get(cacheKey)?.promise === pending) this.inFlight.delete(cacheKey)
      })

    this.inFlight.set(cacheKey, {
      promise: pending, requestGeneration: options.requestGeneration, retryCount,
      isActive, retain: () => { retained = true },
    })
    return pending
  }

  private pruneExpiredCache(now = Date.now()): void {
    for (const [key, entry] of this.cache) {
      if (entry.expiresAt <= now) this.cache.delete(key)
    }
  }

  invalidate(track: TrackInfo, settings: PlaybackSourceSettings): void {
    const key = playbackPrefetchCacheId(track, settings)
    for (const variant of [key, `${key}|hls`]) {
      this.cache.delete(variant)
      this.inFlight.delete(variant)
    }
  }

  clear(): void {
    this.cache.clear()
    this.inFlight.clear()
  }
}

/** 分享给别人的链接、测试解析都不换源；下载和播放同一套规则 */
function asksMods(track: TrackInfo, kind: PlaybackSourceKind, options: PlaybackResolveOptions): boolean {
  if (kind === 'mod' || options.allowFallback === false && options.purpose !== 'download') return false
  return modAudio()?.canReplace(track, true) ?? false
}

function trustedDirectStreamCandidates(
  track: TrackInfo,
  kind: PlaybackSourceKind,
  directUrl: string,
): string[] {
  const raw = track.syncPayload?.streamUrls
  if (!Array.isArray(raw)) return []
  const channelId = kind === 'youtube' ? 'youtubeMusic' : kind
  const trusted = trustedInboundStreamUrls(channelId, raw)
  // 仅关联到本次主直链的候选才能进入播放，旧载荷不能附加无关资源
  return trusted.includes(directUrl) ? trusted.filter(url => url !== directUrl) : []
}

export const playbackUrlResolver = new PlaybackUrlResolver()

export async function resolvePlaybackResult(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  options: PlaybackResolveOptions = {},
): Promise<PlaybackResolution> {
  return playbackUrlResolver.resolve(track, settings, options)
}

export async function resolvePlaybackSource(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
): Promise<ResolvedPlaybackSource | null> {
  const result = await resolvePlaybackResult(track, settings)
  return result.type === 'success' ? result : null
}

function downloadFailure(result: Exclude<PlaybackResolution, ResolvedPlaybackSource>): Error {
  const message = 'message' in result && result.message || 'No downloadable stream'
  const reason = result.type === 'failure' ? result.reason : undefined
  // 模组说了为什么不让下，留着给用户看
  return reason?.startsWith('mod_') ? new PlaybackFailure(reason, message, 'definitive') : new Error(message)
}

const previewFailure = ({ source, notice }: ResolvedPlaybackSource): Error => source === 'mod'
  ? new PlaybackFailure('mod_preview', notice?.text ?? '', 'definitive')
  : new Error('Preview audio cannot be saved as a full download')

/** `isWanted` 返回 false 后不再重试：限流时一次等待可以很长，取消了的下载不该继续占用请求额度 */
export async function resolveDownloadSource(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  isWanted: () => boolean = () => true,
): Promise<ResolvedPlaybackSource> {
  const result = await resolvePlaybackResult(track, settings, {
    forceRefresh: true, allowFallback: false, preferM4a: true, purpose: 'download',
    // 播放器也在等同一个结果时不能停
    shouldContinue: retained => retained || isWanted(),
  })
  if (result.type !== 'success') throw downloadFailure(result)
  if (result.isPreview) throw previewFailure(result)
  const candidates = uniqueUrls([result.url, ...result.candidateUrls])
    .map((_, index) => selectPlaybackCandidate(result, index))
  // 服务器只有原文件一种音质，没有别的可换；后端也能用 FFmpeg 校验它
  const rejected = getPlaybackSourceKind(track) === 'subsonic' ? undecodableCodec : undownloadableCodec
  const playable = candidates.find(candidate => !rejected(candidate.codec ?? candidate.audioInfo?.codecLabel))
  if (!playable) throw new Error('No downloadable stream has a supported audio codec')
  return playable
}

export function playbackCacheWriteOptions(
  resolved: ResolvedPlaybackSource,
  candidateIndex: number,
): PlaybackCacheWriteOptions {
  if (resolved.isPreview || resolved.source === 'local') return {}
  const selected = selectPlaybackCandidate(resolved, candidateIndex)
  if (candidateIndex !== 0 && selected !== resolved) {
    return { cacheKey: selected.cacheKey, expectedContentLength: selected.expectedContentLength }
  }
  const primaryCacheKey = resolved.cacheKeyOverride || resolved.cacheKey
  if (candidateIndex !== 0) {
    // 候选流与主流同属首选音质，写进同一个稳定键（对齐 Android）；
    // 不能把含短时签名的完整 URL 写进键，否则每次刷新都会生成永不复用的缓存文件（SR-08）
    return { cacheKey: primaryCacheKey }
  }
  return {
    cacheKey: primaryCacheKey,
    expectedContentLength: resolved.expectedContentLength,
    ...(resolved.expectedContentMd5 ? { expectedContentMd5: resolved.expectedContentMd5 } : {}),
  }
}

export function selectPlaybackCandidate(resolved: ResolvedPlaybackSource, candidateIndex: number): ResolvedPlaybackSource {
  if (candidateIndex === 0) return resolved
  const urls = resolved.source === 'local'
    ? [resolved.url, ...resolved.candidateUrls].filter((url, index, values) => values.indexOf(url) === index)
    : uniqueUrls([resolved.url, ...resolved.candidateUrls])
  const url = urls[candidateIndex]
  const candidate = resolved.candidateDetails?.find(item => item.url === url)
  if (!candidate) return resolved
  return {
    ...resolved,
    ...candidate,
    cacheKeyOverride: undefined,
    expectedContentMd5: undefined,
    candidateUrls: [],
    candidateDetails: undefined,
  }
}

function settingsWithQualityOverride(
  settings: PlaybackSourceSettings,
  kind: PlaybackSourceKind,
  qualityOverride?: string,
): PlaybackSourceSettings {
  if (!qualityOverride) return settings
  if (kind === 'netease') return { ...settings, neteaseQuality: qualityOverride }
  if (kind === 'qq') return { ...settings, qqMusicQuality: qualityOverride }
  if (kind === 'bilibili') return { ...settings, biliQuality: qualityOverride }
  if (kind === 'subsonic') return settings
  if (kind === 'mod') return { ...settings, modQuality: qualityOverride }
  return { ...settings, youtubeQuality: qualityOverride }
}

function neteaseQualityFallbacks(preferred: string): string[] {
  const preferredIndex = NETEASE_QUALITY_FALLBACK_ORDER.indexOf(preferred)
  return preferredIndex >= 0
    ? NETEASE_QUALITY_FALLBACK_ORDER.slice(preferredIndex)
    : [preferred, 'exhigh', 'standard'].filter(
      (quality, index, values) => quality && values.indexOf(quality) === index,
    )
}

function trackValue(track: TrackInfo, kind: PlaybackSourceKind): string {
  const payloadAudioId = syncPayloadString(track, 'audioId', 'audio_id')
  if (payloadAudioId) return kind === 'bilibili' ? payloadAudioId.split(':')[0] || '' : payloadAudioId
  if (kind === 'youtube') {
    const mediaUri = syncPayloadString(track, 'mediaUri', 'media_uri')
    const videoId = mediaUri
      ?.match(/^ytmusic:\/\/video\/([^?]+)/i)?.[1]
    if (videoId) return videoId
  }
  const prefix = `${kind}:`
  const sourceId = track.id.toLowerCase().startsWith(prefix) ? track.id.slice(prefix.length) : track.id
  return kind === 'bilibili' ? sourceId.split(':')[0] || '' : sourceId
}

function syncPayloadString(track: TrackInfo, ...keys: string[]): string | undefined {
  for (const key of keys) {
    const value = track.syncPayload?.[key]
    if (typeof value === 'string' && value.trim()) return value.trim()
    if (typeof value === 'number' && Number.isFinite(value)) return String(value)
  }
  return undefined
}

function stablePlaybackCacheKey(
  track: TrackInfo,
  kind: PlaybackSourceKind,
  quality: string,
): string {
  if (kind === 'mod') return modSongCacheKey(`mod:${trackValue(track, kind)}`, quality)
  const normalizedQuality = quality.trim().toLowerCase() || 'default'
  if (kind === 'netease') {
    return `netease-${trackValue(track, kind)}-${normalizedQuality}`
  }
  if (kind === 'qq') {
    return `qq-${trackValue(track, kind)}-${normalizedQuality}`
  }
  if (kind === 'youtube') {
    return `ytmusic-${trackValue(track, kind)}-${normalizedQuality}`
  }
  if (kind === 'subsonic') {
    return `subsonic-${trackValue(track, kind)}-${normalizedQuality}`
  }

  return bilibiliCacheKey(track, bilibiliPartTag(track) ?? bilibiliCid(track), normalizedQuality)
}

function bilibiliCacheKey(track: TrackInfo, part: string | undefined, quality: string): string {
  return ['bili', trackValue(track, 'bilibili'), part, quality].filter(Boolean).join('-')
}

/**
 * 没写明分 P 的歌按歌名选分 P，同一视频的两首可能不是同一段音频，靠它分开存（对齐 Android biliPartTag）。
 * 开头的字母让它不会和数字的 cid 混淆；歌曲自己写明了分 P 时为空
 */
function bilibiliPartTag(track: TrackInfo): string | undefined {
  if (Number.parseInt(bilibiliCid(track) ?? '', 10) > 0) return undefined
  const { title, legacyId } = bilibiliSongHints(track)
  // 数字 id 还要看它是不是旧版打包的分 P 编号
  const packed = legacyId && isNumericBiliId(trackValue(track, 'bilibili'))
  return `n${packed ? 'p' : ''}|${title.trim()}`
}

const isNumericBiliId = (id: string): boolean => /^\d+$/.test(id)

/** 旧版不看歌名就存。视频只有一段时那份一定是这首歌，改到新键下接着用；有几段时说不准，不再读它 */
async function adoptSharedBilibiliCache(track: TrackInfo, cacheKey: string, quality: string): Promise<void> {
  const fromKey = bilibiliCacheKey(track, bilibiliCid(track), quality)
  if (fromKey === cacheKey) return
  // 换不过来就照常下载，原因由后端记下
  await invoke('adopt_cached_audio', { fromKey, toKey: cacheKey }).catch(() => false)
}

function isGoogleVideoHost(hostname: string): boolean {
  return hostname === 'googlevideo.com' || hostname.endsWith('.googlevideo.com')
}

function sharedStreamType(kind: PlaybackSourceKind, value: string): 'direct' | 'hls' {
  if (kind !== 'youtube') return 'direct'
  try {
    const url = new URL(value)
    const trustedHost = isGoogleVideoHost(url.hostname)
    return url.protocol === 'https:' && trustedHost && (!url.port || url.port === '443')
      && (/\/manifest\/hls(?:_|\/)/i.test(url.pathname) || /\.m3u8$/i.test(url.pathname))
      ? 'hls' : 'direct'
  } catch { return 'direct' }
}

function youtubeStreamCacheKey(track: TrackInfo, quality: string, streamType?: 'direct' | 'hls'): string {
  const key = stablePlaybackCacheKey(track, 'youtube', quality)
  return streamType === 'hls' ? `${key}-hls` : key
}

function bilibiliCid(track: TrackInfo): string | undefined {
  const payloadCid = syncPayloadString(track, 'subAudioId', 'sub_audio_id')
  if (payloadCid) return payloadCid
  return track.album?.match(/^Bilibili\|(\d+)/i)?.[1]
}

function bilibiliAlbumBvid(track: TrackInfo): string {
  return track.album?.match(/^Bilibili\|[^|]*\|\s*(BV[0-9A-Za-z]{10})\s*$/i)?.[1] ?? ''
}

/** 缺 cid 时后端核对分 P 用：Android 原始歌名，以及没有 audioId 的旧版打包 id 标记（对齐 Android resolveBiliSong） */
function bilibiliSongHints(track: TrackInfo): { title: string, legacyId: boolean } {
  return {
    title: syncPayloadString(track, 'name', 'originalName', 'original_name') ?? track.title,
    legacyId: !syncPayloadString(track, 'audioId', 'audio_id'),
  }
}

function createSuccess(
  track: TrackInfo,
  source: PlaybackSourceKind,
  settings: PlaybackSourceSettings,
  values: {
    url: string
    candidateUrls?: string[]
    candidateDetails?: PlaybackCandidateDetails[]
    streamType?: 'direct' | 'hls'
    durationMs?: number
    biliVideoSkipTarget?: ResolvedBiliVideoTarget
    mimeType?: string
    expectedContentLength?: number
    expectedContentMd5?: string
    isPreview?: boolean
    audioInfo?: PlaybackAudioInfo
    qualityKey?: string
    cacheKey?: string
    cacheKeyOverride?: string
    bitrate?: number
    codec?: string
    format?: string
  },
): ResolvedPlaybackSource {
  const qualityKey = values.qualityKey ?? defaultQualityKey(track, source, settings)
  const cacheKey = values.cacheKey ?? stablePlaybackCacheKey(track, source, qualityKey)
  const audioInfo = values.audioInfo ?? createAudioInfo(
    source,
    qualityKey,
    values.codec,
    values.mimeType,
    values.bitrate,
  )
  if (audioInfo && !audioInfo.specLabel) {
    audioInfo.specLabel = buildPlaybackSpecLabel(audioInfo)
  }
  return {
    type: 'success',
    url: values.url,
    candidateUrls: uniqueUrls(values.candidateUrls),
    candidateDetails: values.candidateDetails,
    streamType: values.streamType,
    durationMs: values.durationMs,
    biliVideoSkipTarget: values.biliVideoSkipTarget,
    mimeType: values.mimeType,
    expectedContentLength: values.expectedContentLength,
    expectedContentMd5: values.expectedContentMd5,
    isPreview: values.isPreview,
    audioInfo,
    cacheKeyOverride: values.cacheKeyOverride,
    cacheKey,
    source,
    qualityKey,
    bitrate: values.bitrate,
    codec: values.codec ?? audioInfo?.codecLabel,
    format: values.format,
  }
}

const defaultQualityKey = (track: TrackInfo, source: PlaybackSourceKind, settings: PlaybackSourceSettings): string =>
  source === 'mod' ? modQualityFor(track, settings) : qualityForSource(source, settings)

function qualityForSource(
  source: Exclude<PlaybackSourceKind, 'mod'>,
  settings: PlaybackSourceSettings,
): string {
  if (source === 'netease') return settings.neteaseQuality
  if (source === 'qq') return settings.qqMusicQuality
  if (source === 'bilibili') return settings.biliQuality
  if (source === 'subsonic') return SERVER_QUALITY
  return settings.youtubeQuality
}

function createAudioInfo(
  source: PlaybackAudioSource,
  qualityKey?: string,
  codec?: string,
  mimeType?: string,
  bitrate?: number,
): PlaybackAudioInfo {
  const bitrateKbps = normalizeBitrateKbps(bitrate)
  return {
    source,
    qualityKey,
    qualityLabel: qualityKey,
    codecLabel: codec,
    mimeType,
    bitrateKbps,
    specLabel: buildPlaybackSpecLabel({ bitrateKbps }),
  }
}

function ensurePlaybackResolutionActive(options: PlaybackResolveOptions): void {
  if (options.shouldContinue?.() === false) throw new Error('Playback request superseded')
}

function resolveNetease(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  options: PlaybackResolveOptions,
): Promise<ResolvedPlaybackSource | null> {
  const songId = Number.parseInt(trackValue(track, 'netease'), 10)
  const preferred = settings.neteaseQuality.trim().toLowerCase() || 'exhigh'
  const qualities = neteaseQualityFallbacks(preferred)
  let previewFallback: ResolvedPlaybackSource | null = null
  let unavailable = false
  let unrecognized = false
  let requiresLogin = false
  const requestGeneration = options.requestGeneration

  return (async () => {
    // 只有平台明确答复「该音质不可用 / 仅试听」才降一档；传输错误直接抛出交给外层重试，
    // 否则一次超时就会静默降成低音质并被缓存（对齐 Android）
    for (const quality of qualities) {
      ensurePlaybackResolutionActive(options)
      const result = await invoke<{
        url: string | null
        bitrate: number
        format: string
        expected_content_length?: number | null
        expected_content_md5?: string | null
        duration_ms?: number | null
        level?: string | null
        song_id?: number | null
        is_preview?: boolean
        unavailable_reason?: 'requires_login' | 'no_permission' | 'no_play_url' | 'unknown' | null
      }>(
        'get_netease_song_url',
        { songId, quality, requestGeneration },
      )
      ensurePlaybackResolutionActive(options)
      if (result.unavailable_reason === 'requires_login') {
        requiresLogin = true
        continue
      }
      if (result.unavailable_reason === 'unknown') {
        unavailable = false
        unrecognized = true
        break
      }
      if (!result.url) {
        unavailable = result.unavailable_reason === 'no_permission'
        continue
      }
      if (result.song_id != null && result.song_id !== songId) throw new Error('Playback source song identity mismatch')
      const actualQuality = result.level?.trim().toLowerCase() || quality
      const mimeType = normalizeMimeType(result.format)
      const codec = deriveCodecLabel(mimeType) ?? normalizeCodecName(result.format)
      const audioInfo = createAudioInfo(
        'netease',
        actualQuality,
        codec,
        mimeType,
        result.bitrate,
      )
      audioInfo.qualityOptions = NETEASE_QUALITY_OPTIONS
      const resolved = createSuccess(track, 'netease', settings, {
        url: result.url,
        bitrate: result.bitrate,
        codec,
        format: result.format,
        mimeType,
        expectedContentLength: result.expected_content_length ?? undefined,
        expectedContentMd5: result.expected_content_md5 ?? undefined,
        durationMs: result.duration_ms ?? undefined,
        isPreview: result.is_preview === true,
        qualityKey: actualQuality,
        cacheKey: stablePlaybackCacheKey(track, 'netease', preferred),
        audioInfo,
      })
      if (resolved.isPreview) {
        previewFallback = resolved
        continue
      }
      return resolved
    }
    if (previewFallback || unavailable) {
      const fallback = options.allowFallback === false
        ? await options.rescue?.() ?? null
        : await resolveNeteaseFallback(track, settings, options)
      if (fallback) return fallback
    }
    if (previewFallback) return previewFallback
    if (requiresLogin) throw new PlaybackFailure('requires_login', 'Playback requires login')
    // 网易云的拒绝是确定的，但 B 站换源靠搜索和网络，没找到可能只是一时失败，给换源留一次重试（对齐 Android）
    if (unavailable) {
      throw new PlaybackFailure(
        'no_permission',
        'NetEase track is restricted on this account',
        options.allowFallback !== false && settings.neteaseAutoSourceSwitch ? 'unconfirmed' : 'definitive',
      )
    }
    // 非 200、解析不了的应答按瞬时失败重试；答复了却没给地址可能是风控，只再试一次
    throw new PlaybackFailure('no_play_url', 'NetEase returned no playable URL', unrecognized ? 'transient' : 'unconfirmed')
  })()
}

interface FallbackTrack {
  id: string
  title: string
  artist: string
  album: string
  url: string
  duration_ms: number
}

function neteaseFallbackIdentity(track: TrackInfo) {
  return {
    title: syncPayloadString(track, 'originalName', 'original_name') ?? track.title,
    artist: syncPayloadString(track, 'originalArtist', 'original_artist') ?? track.artist,
    durationMs: track.durationMs || 0,
  }
}

async function resolveNeteaseLocalFallback(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  options: PlaybackResolveOptions,
): Promise<ResolvedPlaybackSource | null> {
  if (!settings.neteaseLocalSourceFallback) return null
  ensurePlaybackResolutionActive(options)
  const local = await invoke<FallbackTrack[]>('find_netease_local_sources', {
    ...neteaseFallbackIdentity(track), songId: trackValue(track, 'netease'),
  }).catch(() => [])
  ensurePlaybackResolutionActive(options)
  if (local.length === 0) return null
  const details = local.map(candidate => {
    const format = candidate.url.split(/[\\/]/).pop()?.split('.').pop()?.toLowerCase()
    const mimeType = normalizeMimeType(format ?? '')
    return {
      url: candidate.url, durationMs: candidate.duration_ms,
      qualityKey: '', cacheKey: '', format,
      audioInfo: { source: 'local' as const, mimeType, codecLabel: deriveCodecLabel(mimeType) },
    }
  })
  const selected = details[0]!
  return {
    ...selected, type: 'success', source: 'local',
    candidateUrls: local.slice(1).map(candidate => candidate.url),
    candidateDetails: details.slice(1),
  }
}

async function resolveNeteaseFallback(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  options: PlaybackResolveOptions,
): Promise<ResolvedPlaybackSource | null> {
  ensurePlaybackResolutionActive(options)
  const identity = neteaseFallbackIdentity(track)
  const local = await resolveNeteaseLocalFallback(track, settings, options)
  if (local) return local
  const replaced = await options.rescue?.()
  if (replaced) return replaced
  if (settings.neteaseAutoSourceSwitch) {
    ensurePlaybackResolutionActive(options)
    const candidates = await invoke<FallbackTrack[]>('find_netease_bili_sources', {
      ...identity, requestGeneration: options.requestGeneration,
    }).catch(error => {
      if (/superseded/i.test(String(error))) throw error
      return []
    })
    ensurePlaybackResolutionActive(options)
    let primary: ResolvedPlaybackSource | null = null
    const alternates: PlaybackCandidateDetails[] = []
    for (const candidate of candidates) {
      ensurePlaybackResolutionActive(options)
      try {
        const alternate = await resolveBilibili({
          ...track, ...candidate, durationMs: candidate.duration_ms, audioUrl: '',
          source: 'bilibili', syncPayload: undefined,
        }, settings, options)
        ensurePlaybackResolutionActive(options)
        if (!alternate) continue
        if (!primary) {
          primary = { ...alternate, durationMs: candidate.duration_ms || track.durationMs }
        } else {
          for (const index of [0, ...alternate.candidateUrls.map((_, index) => index + 1)]) {
            const selected = selectPlaybackCandidate(alternate, index)
            alternates.push({
              url: index === 0 ? alternate.url : alternate.candidateUrls[index - 1]!,
              qualityKey: selected.qualityKey, cacheKey: selected.cacheKey,
              durationMs: candidate.duration_ms || track.durationMs,
              audioInfo: selected.audioInfo ?? createAudioInfo('bilibili', selected.qualityKey),
              mimeType: selected.mimeType, bitrate: selected.bitrate, codec: selected.codec,
              expectedContentLength: selected.expectedContentLength,
              biliVideoSkipTarget: selected.biliVideoSkipTarget,
            })
          }
        }
      } catch (error) {
        if (/superseded/i.test(String(error))) throw error
      }
    }
    if (primary) return {
      ...primary,
      candidateUrls: [...primary.candidateUrls, ...alternates.map(candidate => candidate.url)],
      candidateDetails: [...(primary.candidateDetails ?? []), ...alternates],
    }
  }
  return null
}

function resolveQq(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  options: PlaybackResolveOptions = {},
): Promise<ResolvedPlaybackSource | null> {
  const songMid = trackValue(track, 'qq')
  const quality = settings.qqMusicQuality
  return invoke<{ url: string | null; bitrate: number; format: string }>(
    'get_qq_song_url',
    { songMid, quality, requestGeneration: options.requestGeneration },
  ).then(result => {
    if (!result.url) return null
    const mimeType = normalizeMimeType(result.format)
    const codec = deriveCodecLabel(mimeType) ?? normalizeCodecName(result.format)
    const audioInfo = createAudioInfo('qq', quality, codec, mimeType, result.bitrate)
    audioInfo.qualityOptions = [{ key: quality, label: quality }]
    return createSuccess(track, 'qq', settings, {
      url: result.url,
      bitrate: result.bitrate,
      codec,
      format: result.format,
      mimeType,
      cacheKey: stablePlaybackCacheKey(track, 'qq', quality),
      audioInfo,
    })
  })
}

interface BiliAudioCandidate {
  url: string
  bandwidth: number
  codecs: string
  quality_key?: string
  mime_type?: string
}

interface BiliAudioResult extends BiliAudioCandidate {
  candidates?: BiliAudioCandidate[]
  bvid?: string
  cid?: number
  /** 实际分 P 的时长，社区跳过片段按它核对视频版本 */
  duration_ms?: number | null
  /** 视频只有一个分 P */
  single_part?: boolean
}

/** 首选流解不了（FFmpeg 没加载上时的杜比 E-AC-3）就换成第一条能解的候选，不必等播放失败再回退 */
function preferDecodableBiliStream(result: BiliAudioResult): BiliAudioResult {
  if (!undecodableCodec(result.codecs)) return result
  const replacement = result.candidates
    ?.find(candidate => isDirectStreamUrl(candidate.url) && !undecodableCodec(candidate.codecs))
  if (!replacement) return result
  return {
    ...result,
    url: replacement.url,
    bandwidth: replacement.bandwidth,
    codecs: replacement.codecs,
    quality_key: replacement.quality_key,
    mime_type: replacement.mime_type,
  }
}

function resolveBilibili(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  options: PlaybackResolveOptions = {},
): Promise<ResolvedPlaybackSource | null> {
  const biliId = trackValue(track, 'bilibili')
  const isAvid = isNumericBiliId(biliId)
  const cid = bilibiliCid(track)
  const quality = settings.biliQuality

  return invoke<BiliAudioResult>('get_bili_audio_url', {
    // avid 路径下传 album 里存的 BV，后端只拿它和 view 并行预取 playurl
    bvid: isAvid ? bilibiliAlbumBvid(track) : biliId,
    avid: isAvid ? Number.parseInt(biliId, 10) : null,
    cid: cid ? Number.parseInt(cid, 10) : null,
    quality,
    requestGeneration: options.requestGeneration,
    hints: bilibiliSongHints(track),
  }).then(preferDecodableBiliStream).then(async result => {
    if (!result.url) return null
    const candidates = (result.candidates ?? [])
      .filter(candidate => isDirectStreamUrl(candidate.url))
      .map(candidate => candidate.url)
    const actualQuality = result.quality_key || quality
    const biliVideoSkipTarget: ResolvedBiliVideoTarget | undefined = result.bvid?.trim()
      && typeof result.cid === 'number' && Number.isSafeInteger(result.cid) && result.cid > 0
      ? { bvid: result.bvid.trim(), cid: result.cid }
      : undefined
    if (biliVideoSkipTarget && typeof result.duration_ms === 'number' && result.duration_ms > 0) {
      biliVideoSkipTarget.durationMs = result.duration_ms
    }
    const preferredQuality = preferredCacheQuality('bilibili', quality)
    const preferredKey = stablePlaybackCacheKey(track, 'bilibili', preferredQuality)
    if (result.single_part && !isAvid) await adoptSharedBilibiliCache(track, preferredKey, preferredQuality)
    const mimeType = normalizeMimeType(result.mime_type) || mimeTypeForCodec(result.codecs)
    const codec = normalizeCodecName(result.codecs)
    // 只列出这条视频实际提供的音质（对齐 Android），首选音质不可用时不应出现在切换列表里
    const offered = new Set([actualQuality, ...(result.candidates ?? [])
      .map(candidate => candidate.quality_key || inferBiliQualityKey(candidate.bandwidth, candidate.codecs))])
    const availableQualityKeys = BILI_QUALITY_OPTION_ORDER.filter(key => offered.has(key))
    return createSuccess(track, 'bilibili', settings, {
      url: result.url,
      biliVideoSkipTarget,
      candidateUrls: candidates.filter(url => url !== result.url),
      candidateDetails: (result.candidates ?? []).filter(candidate => isDirectStreamUrl(candidate.url)).map(candidate => {
        const key = candidate.quality_key || inferBiliQualityKey(candidate.bandwidth, candidate.codecs)
        const candidateMime = normalizeMimeType(candidate.mime_type) || mimeTypeForCodec(candidate.codecs)
        const candidateCodec = normalizeCodecName(candidate.codecs)
        return {
          url: candidate.url, qualityKey: key, cacheKey: preferredKey,
          bitrate: candidate.bandwidth, codec: candidateCodec, mimeType: candidateMime,
          audioInfo: createAudioInfo('bilibili', key, candidateCodec, candidateMime, candidate.bandwidth),
        }
      }),
      bitrate: result.bandwidth,
      codec,
      mimeType,
      qualityKey: actualQuality,
      cacheKey: preferredKey,
      audioInfo: {
        source: 'bilibili',
        qualityKey: actualQuality,
        qualityLabel: actualQuality,
        qualityOptions: availableQualityKeys.map(key => ({ key, label: key })),
        codecLabel: codec,
        mimeType,
        bitrateKbps: normalizeBitrateKbps(result.bandwidth),
        specLabel: buildPlaybackSpecLabel({
          bitrateKbps: normalizeBitrateKbps(result.bandwidth),
        }),
      },
    })
  })
}

interface YoutubeAudioStream {
  url: string
  bitrate: number
  mime_type: string
  content_length?: number
  stream_type?: 'direct' | 'hls'
}

// 播放撞上 googlevideo 403 的直链，下一次解析这首歌时交回后端：作废它带的 pot，被拒的客户端往后排（对齐 Android rejectedStreamUrl）
const rejectedYoutubeStreams = new Map<string, string>()
const MAX_REJECTED_YOUTUBE_STREAMS = 16

export function reportRejectedPlaybackStream(track: TrackInfo, streamUrl: string | null | undefined): void {
  if (getPlaybackSourceKind(track) !== 'youtube' || !streamUrl) return
  try {
    const url = new URL(streamUrl)
    if (url.protocol !== 'https:' || !isGoogleVideoHost(url.hostname)) return
  } catch { return }
  const videoId = trackValue(track, 'youtube')
  if (!videoId) return
  rejectedYoutubeStreams.delete(videoId)
  rejectedYoutubeStreams.set(videoId, streamUrl)
  for (const oldest of rejectedYoutubeStreams.keys()) {
    if (rejectedYoutubeStreams.size <= MAX_REJECTED_YOUTUBE_STREAMS) break
    rejectedYoutubeStreams.delete(oldest)
  }
}

function takeRejectedYoutubeStream(videoId: string): string | undefined {
  const streamUrl = rejectedYoutubeStreams.get(videoId)
  rejectedYoutubeStreams.delete(videoId)
  return streamUrl
}

function resolveYoutube(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  options: PlaybackResolveOptions = {},
): Promise<ResolvedPlaybackSource | null> {
  const videoId = trackValue(track, 'youtube')
  const quality = settings.youtubeQuality
  return invoke<YoutubeAudioStream[]>('get_youtube_audio_url', {
    videoId,
    playbackSource: settings.youtubePlaybackSource ?? 'automatic',
    forceRefresh: options.forceRefresh ?? false,
    avoidDirect: options.avoidDirect ?? false,
    requestGeneration: options.requestGeneration,
    rejectedStreamUrl: takeRejectedYoutubeStream(videoId),
  })
    .then(streams => {
      const ordered = orderYoutubeStreams(streams ?? [], quality, options.preferM4a ?? false)
      const primary = ordered[0]
      if (!primary?.url) return null
      const mimeType = normalizeMimeType(primary.mime_type)
      const codec = deriveCodecLabel(primary.mime_type)
      const bitrateKbps = normalizeBitrateKbps(primary.bitrate)
      return createSuccess(track, 'youtube', settings, {
        url: primary.url,
        streamType: primary.stream_type ?? 'direct',
        candidateUrls: ordered.slice(1).map(stream => stream.url),
        candidateDetails: ordered.slice(1).map(stream => ({
          url: stream.url, qualityKey: quality, cacheKey: youtubeStreamCacheKey(track, quality, stream.stream_type),
          streamType: stream.stream_type ?? 'direct',
          bitrate: stream.bitrate, codec: deriveCodecLabel(stream.mime_type), format: stream.mime_type,
          mimeType: normalizeMimeType(stream.mime_type), expectedContentLength: stream.content_length,
          audioInfo: createAudioInfo('youtube', youtubeQualityFromBitrate(stream.bitrate) ?? quality, deriveCodecLabel(stream.mime_type), normalizeMimeType(stream.mime_type), stream.bitrate),
        })),
        bitrate: primary.bitrate,
        codec,
        format: primary.mime_type,
        mimeType,
        expectedContentLength: primary.content_length,
        qualityKey: quality,
        cacheKey: youtubeStreamCacheKey(track, quality, primary.stream_type),
        audioInfo: {
          source: 'youtube',
          qualityKey: youtubeQualityFromBitrate(primary.bitrate) ?? quality,
          qualityLabel: youtubeQualityFromBitrate(primary.bitrate) ?? quality,
          qualityOptions: YOUTUBE_QUALITY_OPTIONS,
          codecLabel: codec,
          mimeType,
          bitrateKbps,
          specLabel: buildPlaybackSpecLabel({ bitrateKbps }),
        },
      })
    })
}

/** 后端用 null 表示服务器没给 */
function given<T>(value: T | null): T | undefined {
  return value ?? undefined
}

/** 地址是后端认得的占位地址，签名在发送时才补上；下载按最新的格式信息取 */
async function resolveServerSong(
  track: TrackInfo,
  settings: PlaybackSourceSettings,
  options: PlaybackResolveOptions,
): Promise<ResolvedPlaybackSource | null> {
  const { url, details } = await fetchServerAudioSource(`subsonic:${trackValue(track, 'subsonic')}`, options.preferM4a)
  ensurePlaybackResolutionActive(options)
  const mimeType = given(details.mimeType)
  const codec = given(details.codecLabel)
  const audioInfo: PlaybackAudioInfo = {
    ...createAudioInfo('subsonic', SERVER_QUALITY, codec, mimeType),
    // 单位已经明确是 kbps；高采样率 PCM 会超过一万，不能再按数值大小猜单位
    bitrateKbps: details.bitrateKbps || undefined,
    sampleRateHz: given(details.sampleRateHz),
    bitDepth: given(details.bitDepth),
    channelCount: given(details.channelCount),
    specLabel: undefined,
  }
  return createSuccess(track, 'subsonic', settings, {
    url,
    durationMs: given(details.durationMs),
    mimeType,
    codec,
    expectedContentLength: options.preferM4a ? given(details.size) : undefined,
    format: given(details.suffix),
    bitrate: audioInfo.bitrateKbps,
    audioInfo,
  })
}

type YoutubeQualityTier = 'low' | 'medium' | 'high' | 'very_high'

/** 与 Android YouTubeMusicPlaybackQuality.fromSetting 一致 */
function youtubeQualityTier(quality: string): YoutubeQualityTier {
  switch (quality.trim().toLowerCase()) {
    case 'low':
    case 'standard':
      return 'low'
    case 'medium':
      return 'medium'
    case 'high':
    case 'higher':
      return 'high'
    default:
      return 'very_high'
  }
}

/** 各档的最低码率（Android MINIMUM_BITRATE_KBPS） */
const YOUTUBE_MINIMUM_BITRATE: Record<YoutubeQualityTier, number> = {
  low: 0,
  medium: 96_000,
  high: 128_000,
  very_high: 160_000,
}

/**
 * 候选流排序，对齐 Android 的 YouTube 取流：
 * 解不了的编码（FFmpeg 没加载上时的 Opus 等）排最后；`preferM4a` 时 m4a 整组在前；
 * 组内直连优先，只有 HLS 达到所选音质的最低码率而直连达不到时才让 HLS 在前；
 * 每一类再按音质档挑：低档从最低码率起，中/高档从刚过 96k/128k 的那条起，极高档从最高起。
 */
function orderYoutubeStreams(
  streams: YoutubeAudioStream[],
  quality: string,
  preferM4a: boolean,
): YoutubeAudioStream[] {
  const tier = youtubeQualityTier(quality)
  const usable = streams.filter(stream => isDirectStreamUrl(stream.url))
  const decodable = usable.filter(stream => !undecodableCodec(deriveCodecLabel(stream.mime_type)))
  const undecodable = usable.filter(stream => undecodableCodec(deriveCodecLabel(stream.mime_type)))
  const groups = preferM4a
    ? [decodable.filter(isM4aStream), decodable.filter(stream => !isM4aStream(stream)), undecodable]
    : [decodable, undecodable]
  return groups.flatMap(group => {
    const direct = orderByYoutubeQualityTier(group.filter(isDirectDelivery), tier)
    const hls = orderByYoutubeQualityTier(group.filter(stream => !isDirectDelivery(stream)), tier)
    const minimum = YOUTUBE_MINIMUM_BITRATE[tier]
    const hlsFirst = direct.length > 0 && hls.length > 0
      && direct[0].bitrate < minimum && hls[0].bitrate >= minimum
    return hlsFirst ? [...hls, ...direct] : [...direct, ...hls]
  })
}

/** Android YouTubePlayerResponseParsers.orderCandidatesByQualityTier */
function orderByYoutubeQualityTier(streams: YoutubeAudioStream[], tier: YoutubeQualityTier): YoutubeAudioStream[] {
  const tieBreak = (a: YoutubeAudioStream, b: YoutubeAudioStream) =>
    youtubeMimePreference(b.mime_type) - youtubeMimePreference(a.mime_type)
    || (b.content_length ?? 0) - (a.content_length ?? 0)
  const descending = [...streams].sort((a, b) => b.bitrate - a.bitrate || tieBreak(a, b))
  const ascending = [...streams].sort((a, b) => a.bitrate - b.bitrate || tieBreak(a, b))
  if (tier === 'low') return ascending
  if (tier === 'very_high') return descending
  const threshold = YOUTUBE_MINIMUM_BITRATE[tier]
  const index = ascending.findIndex(stream => stream.bitrate >= threshold)
  if (index < 0) return descending
  return [...ascending.slice(index), ...ascending.slice(0, index).reverse()]
}

function isDirectDelivery(stream: YoutubeAudioStream): boolean {
  return (stream.stream_type ?? 'direct') === 'direct'
}

function youtubeMimeBase(mimeType?: string): string {
  return mimeType?.split(';', 1)[0]?.trim().toLowerCase() ?? ''
}

function isM4aStream(stream: YoutubeAudioStream): boolean {
  return ['audio/mp4', 'audio/m4a', 'audio/aac'].includes(youtubeMimeBase(stream.mime_type))
}

/** Android PLAYABLE_MIME_SCORES：HLS 播放列表 > m4a > webm */
function youtubeMimePreference(mimeType?: string): number {
  const base = youtubeMimeBase(mimeType)
  if (base === 'application/x-mpegurl' || base === 'application/vnd.apple.mpegurl') return 3
  if (['audio/mp4', 'audio/m4a', 'audio/aac'].includes(base)) return 2
  if (base === 'audio/webm') return 1
  return 0
}

function inferBiliQualityKey(bandwidth: number, codecs: string): string {
  const normalized = codecs.toLowerCase()
  if (normalized === 'ec-3' || normalized.includes('e-ac-3')) return 'dolby'
  if (normalized === 'flac') return 'lossless'
  const bitrateKbps = normalizeBitrateKbps(bandwidth) ?? 0
  if (bitrateKbps >= 180) return 'high'
  if (bitrateKbps >= 120) return 'medium'
  return 'low'
}

function normalizeMimeType(value?: string): string | undefined {
  const normalized = value?.split(';', 1)[0]?.trim().toLowerCase()
  if (!normalized) return undefined
  if (normalized.includes('/')) return normalized
  const mimeByFormat: Record<string, string> = {
    flac: 'audio/flac',
    mp3: 'audio/mpeg',
    mpeg: 'audio/mpeg',
    aac: 'audio/aac',
    m4a: 'audio/mp4',
    mp4: 'audio/mp4',
    opus: 'audio/webm',
    vorbis: 'audio/ogg',
  }
  return mimeByFormat[normalized] ?? `audio/${normalized}`
}

function mimeTypeForCodec(codec?: string): string | undefined {
  const normalized = codec?.toLowerCase().trim()
  if (!normalized) return undefined
  if (normalized === 'flac') return 'audio/flac'
  if (normalized === 'ec-3' || normalized.includes('e-ac-3')) return 'audio/eac3'
  if (normalized.includes('opus')) return 'audio/webm'
  if (normalized.includes('mp4a') || normalized.includes('aac')) return 'audio/mp4'
  if (normalized.includes('mp3') || normalized === 'mpeg') return 'audio/mpeg'
  return undefined
}

function deriveCodecLabel(mimeType?: string): string | undefined {
  const declaredCodec = mimeType?.match(/codecs\s*=\s*["']?([^;"',]+)/i)?.[1]
  if (declaredCodec) return normalizeCodecName(declaredCodec)
  const normalized = mimeType?.split(';', 1)[0]?.trim().toLowerCase()
  if (!normalized) return undefined
  const codecByMime: Record<string, string> = {
    'audio/flac': 'FLAC',
    'audio/eac3': 'E-AC-3',
    'audio/e-ac-3': 'E-AC-3',
    'audio/mp4': 'AAC',
    'audio/aac': 'AAC',
    'audio/mpeg': 'MP3',
    'audio/mp3': 'MP3',
    'audio/webm': 'OPUS',
    'audio/ogg': 'Vorbis',
  }
  return codecByMime[normalized] ?? normalized.split('/').pop()?.toUpperCase()
}

// 后端能解码的编码，名称与 get_decoder_capabilities 一致（小写）。能力查询到达前、
// 或 FFmpeg 没加载上时只有内置解码器可用
const BUILT_IN_DECODABLE_CODECS = ['aac', 'mp3', 'flac', 'vorbis', 'pcm']
/** 需要 FFmpeg 才能解码的编码；两张表里都没有的编码当作未知，不拦 */
const FFMPEG_CODECS = ['opus', 'e-ac-3', 'ac-3', 'alac', 'ape', 'wavpack', 'dsd', 'dts']
let decodableCodecs = new Set(BUILT_IN_DECODABLE_CODECS)

/** 由播放器拿到后端的解码能力后调用 */
export function setDecodableCodecs(codecs: readonly string[]): void {
  decodableCodecs = new Set([
    ...BUILT_IN_DECODABLE_CODECS,
    ...codecs.map(codec => codec.trim().toLowerCase()),
  ])
}

function ffmpegCodec(codec?: string): string | undefined {
  const name = normalizeCodecName(codec)?.toLowerCase()
  return name && FFMPEG_CODECS.includes(name) ? name : undefined
}

/** 需要 FFmpeg 而当前解不了的编码 */
export function undecodableCodec(codec?: string): boolean {
  const name = ffmpegCodec(codec)
  return !!name && !decodableCodecs.has(name)
}

/** 下载落盘后的校验与写标签只认内置解码器能解的格式，需要 FFmpeg 的编码不选 */
function undownloadableCodec(codec?: string): boolean {
  return !!ffmpegCodec(codec)
}

function normalizeCodecName(codec?: string): string | undefined {
  if (!codec) return undefined
  const raw = codec.trim()
  const lower = raw.toLowerCase()
  const family = lower.split('.', 1)[0]
  const codecMap: Record<string, string> = {
    flac: 'FLAC',
    mp3: 'MP3',
    mpeg: 'MP3',
    aac: 'AAC',
    mp4a: 'AAC',
    opus: 'OPUS',
    vorbis: 'Vorbis',
    'ec-3': 'E-AC-3',
    'e-ac-3': 'E-AC-3',
    eac3: 'E-AC-3',
    ac3: 'AC-3',
    'ac-3': 'AC-3',
    alac: 'ALAC',
    ape: 'APE',
    wavpack: 'WavPack',
    dsd: 'DSD',
    dts: 'DTS',
  }
  return codecMap[lower] ?? codecMap[family] ?? raw
}

function uniqueUrls(urls: string[] = []): string[] {
  return urls
    .map(url => url.trim())
    .filter(isDirectStreamUrl)
    .filter((url, index, values) => values.indexOf(url) === index)
}

/** -404 啥都木有、62002 稿件不可见、62004 审核中、62012 仅 UP 主自己可见 */
const BILI_DEFINITIVE_UNAVAILABLE_CODE = /\bcode=(?:-404|62002|62004|62012)\b/

function classifyPlaybackError(error: unknown): PlaybackResolution {
  const message = error instanceof Error ? error.message : String(error)
  if (error instanceof PlaybackFailure) {
    if (error.reason === 'requires_login') return { type: 'requires_login', message }
    // 受限资源是平台的明确答复，重试不会成功；解析层标了类别时以类别为准
    const retryable = error.kind ? error.kind !== 'definitive' : error.reason !== 'no_permission'
    return { type: 'failure', reason: error.reason, message, retryable, failureKind: error.kind, details: error.details }
  }
  // 只有网易云明确的「需要登录」才提示登录；YouTube 的 LOGIN_REQUIRED 是可重试的取流失败（对齐 Android）
  if (/\bPlayback requires login\b/i.test(message)) return { type: 'requires_login', message }
  if (message.includes(BILI_VIDEO_INFO_UNAVAILABLE)) {
    // 稿件不存在、已删、审核中、仅 UP 主可见是平台的明确答复，重试 5 次只会让自动跳过多等 4 秒
    const definitive = BILI_DEFINITIVE_UNAVAILABLE_CODE.test(message)
    return { type: 'failure', reason: 'video_info_unavailable', message, retryable: !definitive }
  }
  const serverCode = serverErrorCode(message)
  if (serverCode) {
    return { type: 'failure', reason: 'server_error', message, retryable: isTransientServerError(serverCode) }
  }
  // YouTube 只差 GVS PO token：单独提示，免得用户以为是网络或歌曲的问题；令牌可能稍后铸好，照常重试
  if (poTokenUnavailableCode(message)) return { type: 'failure', reason: 'po_token_unavailable', message, retryable: true }
  return { type: 'failure', reason: 'url_error', message, retryable: true }
}

const PLAYBACK_SOURCE_ADAPTERS: PlaybackSourceAdapter[] = [
  {
    kind: 'netease',
    matches: track => getPlaybackSourceKind(track) === 'netease',
    qualityKey: settings => settings.neteaseQuality,
    resolve: resolveNetease,
  },
  {
    kind: 'qq',
    matches: track => getPlaybackSourceKind(track) === 'qq',
    qualityKey: settings => settings.qqMusicQuality,
    resolve: resolveQq,
  },
  {
    kind: 'bilibili',
    matches: track => getPlaybackSourceKind(track) === 'bilibili',
    qualityKey: settings => settings.biliQuality,
    resolve: resolveBilibili,
  },
  {
    kind: 'youtube',
    matches: track => getPlaybackSourceKind(track) === 'youtube',
    qualityKey: settings => settings.youtubeQuality,
    resolve: resolveYoutube,
  },
  {
    kind: 'subsonic',
    matches: track => getPlaybackSourceKind(track) === 'subsonic',
    qualityKey: () => SERVER_QUALITY,
    resolve: resolveServerSong,
  },
  {
    kind: 'mod',
    matches: track => getPlaybackSourceKind(track) === 'mod',
    qualityKey: (settings, track) => modQualityFor(track, settings),
    resolve: async (track, settings, options) => {
      const resolved = await resolveModSong(track, modQualityFor(track, settings), options.purpose ?? 'play')
      ensurePlaybackResolutionActive(options)
      return resolved
    },
  },
]
