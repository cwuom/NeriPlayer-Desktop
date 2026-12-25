import type { Ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { useDownloadStore, type DownloadedTrack } from '@/stores/download'
import { MAX_MEDIA_CACHE_SIZE_MB, MIN_MEDIA_CACHE_SIZE_MB, useSettingsStore } from '@/stores/settings'
import {
  getPlaybackSourceKind,
  isRemotePlaybackTrack,
  modCacheFallbacks,
  normalizeBitrateKbps,
  playbackCacheReadCandidates,
  playbackCacheWriteOptions,
  playbackUrlResolver,
  reportRejectedPlaybackStream,
  resolvePlaybackResult,
  selectPlaybackCandidate,
  type PlaybackCacheReadCandidate,
  type PlaybackCacheWriteOptions,
  type PlaybackResolution,
  type PlaybackResolveOptions,
  type PlaybackSourceKind,
  type PlaybackSourceSettings,
  type ResolvedPlaybackSource,
} from '@/modules/playback/playbackSource'
import { isForbiddenStreamError, keepForbiddenStreamError, PlaybackFailure } from '@/modules/playback/playbackFailure'
import { modAudio, modsGoFirst, rejectModStream, type ModUrlReason } from '@/modules/playback/mods/modAudio'
import { askAboutPreview, chooseTrackQuality, isDecided, recoverWithMods, type PlaybackNotice } from '@/modules/playback/mods/modDecisions'
import { playbackPrefetchManager } from '@/modules/playback/playbackPrefetch'
import { recallPlayedQuality, rememberPlayedQuality } from '@/modules/playback/playedQualityMemory'
import { shouldResolvePlaybackSourceInParallel, type PlaybackLoadStart } from '@/modules/playback/playbackRequest'
import {
  qualityLabelFromKey,
  qualityOptionsFromSource,
  resolvedPlaybackAudioInfo,
} from '@/modules/playback/audioQualityLabels'
import {
  isBiliVideoSkipTrack,
  resolveBiliVideoSkipBvid,
  resolveBiliVideoSkipCid,
  resolveBiliVideoSkipTarget,
  type ResolvedBiliVideoTarget,
} from '@/modules/playback/biliVideoSkip'
import type { AudioInfo } from '@/modules/playback/playbackAudioInfo'
import { isTransientServerError, serverErrorCode } from '@/modules/server/errors'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'
import { getTrackCoverUrl } from '@/utils/trackCover'
import type { TrackInfo } from '@/types/track'
import { tracePlaybackUi } from './trace'
import type { PlayFunction } from './types'
import i18n from '@/i18n'
import { useToastStore } from '@/stores/toast'
import { failureAction } from '@/stores/mods/app/gates'

const log = createLogger('player')

function audioFilePathKey(path: string | undefined | null) {
  const key = (path || '').replace(/\\/g, '/').trim()
  return /^[a-z]:\//i.test(key) || key.startsWith('//') ? key.toLowerCase() : key
}

/** Match downloads by exact ID, or by legacy video ID only when the requested CID agrees. */
function downloadedTrackForPlayback(track: TrackInfo) {
  const downloadStore = useDownloadStore()
  const exact = downloadStore.getDownloadedTrack(track.id)
  if (exact || !isBiliVideoSkipTrack(track)) return exact
  const cid = resolveBiliVideoSkipCid(track)
  if (!cid) return undefined
  const parentId = track.id.match(/^bilibili:([^:]+):\d+$/i)?.[1]
  if (!parentId) return undefined
  const bvid = resolveBiliVideoSkipBvid(track)
  for (const sourceId of new Set([parentId, bvid].filter((value): value is string => !!value))) {
    const legacy = downloadStore.getDownloadedTrack(`bilibili:${sourceId}`)
    if (legacy && resolveBiliVideoSkipCid(legacy) === cid) return legacy
  }
  return undefined
}

export { audioFilePathKey, downloadedTrackForPlayback }

/**
 * 后端预占这次请求，作废旧请求的在途加载；不等待结果，冷启动的缓存查找和地址解析不必排在它后面。
 * keepsPreviousAudible 为 false 时一并静音上一首
 */
export function claimPlaybackRequest(
  track: TrackInfo,
  token: number,
  keepsPreviousAudible: boolean,
  requestStarted: number,
  isCurrent: () => boolean,
) {
  const claimStarted = performance.now()
  void invoke<void>('begin_playback_request', {
    requestGeneration: token,
    trackId: track.id,
    source: getPlaybackSourceKind(track) || track.source || 'local',
    hasCover: !!getTrackCoverUrl(track),
    hasAudioUrl: !!track.audioUrl,
    hasSyncPayload: !!track.syncPayload,
    silencePrevious: !keepsPreviousAudible,
  }).then(() => {
    if (!isCurrent()) return
    tracePlaybackUi(
      'backend_request_claimed',
      track,
      `invokeMs=${Math.round(performance.now() - claimStarted)}, elapsedMs=${Math.round(performance.now() - requestStarted)}`,
      token,
    )
  }).catch((error) => {
    if (isCurrent()) {
      log.warn('playback request preclaim failed:', error)
    }
  })
}

/** 正在释放或改写的音频文件：期间不能再打开它 */
export interface AudioFileMutation {
  trackId: string | null
  requestToken: number | null
  shouldResume: boolean
  releasesCurrentPlayback: boolean
  positionMs: number
  finished: Promise<void>
}

export interface PlaybackLoadStartPlan extends PlaybackLoadStart {
  useCrossfade: boolean
}

/** play 发起的一次加载：代际、起播位置与淡入淡出都由 play 决定 */
export interface PlaybackSourceRequest {
  track: TrackInfo
  token: number
  forceResolve: boolean
  hadPlaybackSessionBeforeRequest: boolean
  requestStarted: number
  transitionFadeOutMs: number
  transitionFadeInMs: number
  /** 这次请求仍是最新的；过期后所有结果都要丢弃 */
  isCurrent: () => boolean
  currentLoadStartPlan: () => PlaybackLoadStartPlan
  markLoadStartApplied: (start: PlaybackLoadStart) => void
}

export interface LoadedPlaybackSource {
  dur: number
  playedFromPlaybackCache: boolean
  playingPreviewClip: boolean
  /** 模组随地址说的话，代替应用自己的试听提示 */
  notice?: PlaybackNotice
}

export interface PlaybackSourceLoaderContext {
  currentTrack: Ref<TrackInfo | null>
  positionMs: Ref<number>
  isPlaying: Ref<boolean>
  isLoadingAudio: Ref<boolean>
  queueSelectionNeedsPlayback: Ref<boolean>
  play: PlayFunction
  /** 暂停中换了音质：记下来，等用户继续时再按新音质装载 */
  switchQualityOnResume: (track: TrackInfo) => void
  playError: Ref<string | null>
  audioInfo: Ref<AudioInfo | null>
  isPlayingFromDownload: Ref<boolean>
  isPlayingFromCache: Ref<boolean>
  currentStreamUrl: Ref<string | null>
  audioFileMutations: Map<string, AudioFileMutation>
  /** 记录本次会话实际打开的下载文件，删除或改写它时据此释放 */
  setLoadedFromDownloadPath: (path: string | null) => void
  /** 下载文件和缓存不依赖在线地址，不参与地址过期检测 */
  resetUrlResolveTime: () => void
  setResolvedStreamUrls: (urls: string[]) => void
  rememberStreamQualities: (resolved: ResolvedPlaybackSource | null) => void
  resetDecodedAudioInfo: () => void
  readLocalAudioInfo: (path: string, requestGeneration: number) => void
  applyResolvedBiliVideoSkipTarget: (track: TrackInfo, target: ResolvedBiliVideoTarget, requestGeneration: number) => void
  takePrefetchedPlaybackUrl: (track: TrackInfo, settings: PlaybackSourceSettings) => ResolvedPlaybackSource | null
  playbackSourceSettings: () => PlaybackSourceSettings
  hasCompleteCachedAudio: (candidates: readonly PlaybackCacheReadCandidate[]) => Promise<boolean>
  /** 解析请求带上当前播放代际，后端据此丢弃过期请求 */
  currentRequestGeneration: () => number
}

/** 直链（一起听）也标记 isPreview 以免进缓存，不能据此提示试听 */
const isPreviewClip = ({ source, isPreview, cacheKey }: ResolvedPlaybackSource): boolean =>
  (source === 'netease' || source === 'mod') && isPreview === true && !cacheKey.endsWith('|direct')

/** 在线装载一首歌时先定下来的几件事 */
interface RemoteStart {
  request: PlaybackSourceRequest
  purpose: ModUrlReason
  settings: PlaybackSourceSettings
  /** 实际播放的音质按它记下来 */
  qualityMemoryKey: string
  cacheCandidates: PlaybackCacheReadCandidate[]
  /** 在线的都放不了时，存着的哪些还能用 */
  spareCandidates: () => PlaybackCacheReadCandidate[]
}

interface PlayedSource {
  dur: number
  /** 真正放出来的那个候选 */
  source: ResolvedPlaybackSource
}

const msSince = (started: number): number => Math.round(performance.now() - started)

const failedResolution = (error: unknown): PlaybackResolution => ({
  type: 'failure',
  message: error instanceof Error ? error.message : String(error),
  retryable: true,
})

function remoteStart(request: PlaybackSourceRequest, purpose: ModUrlReason, settings: PlaybackSourceSettings): RemoteStart {
  const { track, forceResolve } = request
  const stored = playbackCacheReadCandidates(track, settings)
  // 用户让模组先来的，存着的是平台自己的那份，等模组和平台都放不了再用
  const modsFirst = modsGoFirst(track)
  return {
    request, purpose, settings,
    qualityMemoryKey: stored[0]?.cacheKey ?? '',
    cacheCandidates: forceResolve || modsFirst ? [] : stored,
    spareCandidates: () => (modsFirst ? stored : modCacheFallbacks(track, settings)),
  }
}

function rememberActualQuality(memoryKey: string, { isPreview, source, audioInfo, ...played }: ResolvedPlaybackSource): void {
  if (isPreview || source === 'local') return
  const known: Partial<NonNullable<ResolvedPlaybackSource['audioInfo']>> = audioInfo ?? {}
  rememberPlayedQuality(memoryKey, {
    qualityKey: known.qualityKey ?? played.qualityKey,
    codecLabel: known.codecLabel ?? played.codec,
    bitrateKbps: known.bitrateKbps ?? normalizeBitrateKbps(played.bitrate),
    mimeType: known.mimeType,
  })
}

/** 用后端打开一个候选地址；本机上的那份当文件打开 */
function openCandidate(
  { track, token, transitionFadeOutMs, transitionFadeInMs, isCurrent }: PlaybackSourceRequest, startPlan: PlaybackLoadStartPlan,
  address: string, selected: ResolvedPlaybackSource, cacheWrite: PlaybackCacheWriteOptions,
): Promise<number> {
  const durationHintMs = selected.durationMs || track.durationMs
  if (selected.source === 'local') {
    return playDownloadedFile(
      address, durationHintMs, startPlan.useCrossfade, transitionFadeOutMs, transitionFadeInMs, token, startPlan.positionMs,
    )
  }
  return playRemoteUrl(
    address,
    durationHintMs,
    startPlan.useCrossfade,
    transitionFadeOutMs,
    transitionFadeInMs,
    token,
    isCurrent,
    startPlan.positionMs,
    cacheWrite.cacheKey,
    cacheWrite.expectedContentLength,
    cacheWrite.expectedContentMd5,
    selected.streamType,
  )
}

function resolutionError(resolution: Exclude<PlaybackResolution, ResolvedPlaybackSource>): Error {
  if (resolution.type === 'requires_login') return new PlaybackFailure('requires_login', resolution.message || 'Playback requires login')
  if (resolution.type === 'waiting_for_authoritative_stream') return new Error('Waiting for authoritative playback stream')
  return new PlaybackFailure(resolution.reason ?? 'url_error', resolution.message, resolution.failureKind, resolution.details)
}

/**
 * 一次播放请求的音源装载：已下载文件 → 完整磁盘缓存 → 在线解析（含候选地址与刷新重试）→ 本地文件。
 * 请求过期时返回 null，由 play 直接结束；失败以异常抛给 play 统一处理。换音质重播也在这里作废旧地址
 */
export function createPlaybackSourceLoader(ctx: PlaybackSourceLoaderContext) {
  const {
    currentTrack, positionMs, isPlaying, isLoadingAudio, queueSelectionNeedsPlayback, play, switchQualityOnResume,
    playError, audioInfo, isPlayingFromDownload, isPlayingFromCache, currentStreamUrl, audioFileMutations,
    setLoadedFromDownloadPath, resetUrlResolveTime, setResolvedStreamUrls, rememberStreamQualities,
    resetDecodedAudioInfo, readLocalAudioInfo, applyResolvedBiliVideoSkipTarget, takePrefetchedPlaybackUrl,
    playbackSourceSettings, hasCompleteCachedAudio, currentRequestGeneration,
  } = ctx

  // 换音质重播时地址本来就没有坏，不能告诉模组是坏了
  let switchingQuality = false

  /** 模组可以给正在放的这首歌另选音质 */
  const settingsFor = (track: TrackInfo): PlaybackSourceSettings => {
    const settings = playbackSourceSettings()
    return modAudio()?.chosenSettings(track, settings) ?? settings
  }

  async function resolvePlaybackUrl(track: TrackInfo, options: PlaybackResolveOptions): Promise<PlaybackResolution> {
    return resolvePlaybackResult(track, settingsFor(track), {
      ...options,
      requestGeneration: currentRequestGeneration(),
    })
  }

  /** 没有模组过问时只装载一次，和原来一样 */
  async function loadPlaybackSource(request: PlaybackSourceRequest): Promise<LoadedPlaybackSource | null> {
    const { track, isCurrent } = request
    if (!isRemotePlaybackTrack(track)) return loadSource(request, 'play')
    if (!request.forceResolve) await chooseTrackQuality(track, playbackSourceSettings())
    if (!isCurrent()) return null
    const purpose = request.forceResolve && !switchingQuality ? 'refresh' : 'play'
    return recoverWithMods(track, isCurrent, again => (
      again ? loadSource({ ...request, forceResolve: true }, 'refresh') : loadSource(request, purpose)
    ))
  }

  async function loadSource(request: PlaybackSourceRequest, purpose: ModUrlReason): Promise<LoadedPlaybackSource | null> {
    const { track, isCurrent } = request
    playError.value = null
    audioInfo.value = null
    resetDecodedAudioInfo()
    isPlayingFromDownload.value = false
    isPlayingFromCache.value = false

    if (!isRemotePlaybackTrack(track)) return startLocalFile(request)
    const downloaded = downloadedTrackForPlayback(track)
    if (downloaded?.filePath && !audioFileMutations.has(audioFilePathKey(downloaded.filePath))) {
      const started = await startDownloadedFile(request, downloaded)
      if (started || !isCurrent()) return started
    }
    return startRemote(request, purpose)
  }

  async function startDownloadedFile(
    request: PlaybackSourceRequest, downloaded: DownloadedTrack,
  ): Promise<LoadedPlaybackSource | null> {
    const { track, token, isCurrent } = request
    let dur: number
    try {
      const startPlan = request.currentLoadStartPlan()
      dur = await playDownloadedFile(
        downloaded.filePath,
        downloaded.durationMs || track.durationMs,
        startPlan.useCrossfade,
        request.transitionFadeOutMs,
        request.transitionFadeInMs,
        token,
        startPlan.positionMs,
      )
      if (!isCurrent()) return null
      if (isBiliVideoSkipTrack(track)) {
        const downloadedTarget = resolveBiliVideoSkipTarget({ ...track, album: downloaded.album, syncPayload: undefined })
        if (downloadedTarget) applyResolvedBiliVideoSkipTarget(track, downloadedTarget, token)
      }
      request.markLoadStartApplied(startPlan)
    } catch (e) {
      if (isCurrent()) log.warn('downloaded file unavailable, falling back to online source:', e)
      return null
    }
    setLoadedFromDownloadPath(downloaded.filePath)
    isPlayingFromDownload.value = true
    readLocalAudioInfo(downloaded.filePath, token)
    resetUrlResolveTime()
    return { dur, playedFromPlaybackCache: false, playingPreviewClip: false }
  }

  async function startLocalFile(request: PlaybackSourceRequest): Promise<LoadedPlaybackSource | null> {
    const { track, token } = request
    setLoadedFromDownloadPath(null)
    const startPlan = request.currentLoadStartPlan()
    tracePlaybackUi(
      'backend_file_start',
      track,
      `startMs=${startPlan.positionMs}, crossfade=${startPlan.useCrossfade}`,
      token,
    )
    const dur = await playDownloadedFile(
      track.audioUrl,
      track.durationMs,
      startPlan.useCrossfade,
      request.transitionFadeOutMs,
      request.transitionFadeInMs,
      token,
      startPlan.positionMs,
    )
    if (!request.isCurrent()) return null
    request.markLoadStartApplied(startPlan)
    readLocalAudioInfo(track.audioUrl, token)
    return { dur, playedFromPlaybackCache: false, playingPreviewClip: false }
  }

  /** 完整磁盘缓存 → 在线解析；都放不了时才用存着的另一份 */
  async function startRemote(request: PlaybackSourceRequest, purpose: ModUrlReason): Promise<LoadedPlaybackSource | null> {
    const { track, forceResolve, isCurrent } = request
    setLoadedFromDownloadPath(null)
    // 强制重新解析（切换音质、断流恢复）不读缓存、不用预取结果，否则会重播刚要替换掉的那份
    const settings = settingsFor(track)
    const prefetched = forceResolve ? null : takePrefetchedPlaybackUrl(track, settings)
    const start = remoteStart(request, purpose, settings)
    const hasCompleteCache = await hasCompleteCachedAudio(start.cacheCandidates)
    if (!isCurrent()) return null
    const coldResolution = resolveAhead(start, !!prefetched, hasCompleteCache)
    const cached = await startFromCache(start, start.cacheCandidates)
    if (cached || !isCurrent()) return cached
    try {
      return await startOnline(start, prefetched, coldResolution)
    } catch (error) {
      if (!isCurrent()) return null
      return startFromSpareCache(start, error)
    }
  }

  /** 冷启动时查缓存和取地址同时进行 */
  function resolveAhead(start: RemoteStart, prefetched: boolean, hasCompleteCache: boolean): Promise<PlaybackResolution> | null {
    const { track, token, hadPlaybackSessionBeforeRequest } = start.request
    const resolveInParallel = shouldResolvePlaybackSourceInParallel(hadPlaybackSessionBeforeRequest, prefetched, hasCompleteCache)
    const resolution = resolveInParallel ? resolveFirstUrl(start).catch(failedResolution) : null
    tracePlaybackUi(
      'remote_pipeline_start',
      track,
      `cacheCandidates=${start.cacheCandidates.length}, prefetched=${prefetched}, parallelResolve=${resolveInParallel}`,
      token,
    )
    return resolution
  }

  /** 没有别的可放时交出原来的错误 */
  async function startFromSpareCache(start: RemoteStart, error: unknown): Promise<LoadedPlaybackSource> {
    const spare = isDecided(error) ? [] : start.spareCandidates()
    const loaded = spare.length ? await startFromCache(start, spare) : null
    if (!loaded) throw error
    return loaded
  }

  async function startFromCache(
    { request, qualityMemoryKey }: RemoteStart, candidates: PlaybackCacheReadCandidate[],
  ): Promise<LoadedPlaybackSource | null> {
    const { track, token, requestStarted, isCurrent } = request
    try {
      const startPlan = request.currentLoadStartPlan()
      const cacheLookupStarted = performance.now()
      tracePlaybackUi(
        'cache_lookup_start',
        track,
        `candidates=${candidates.length}, startMs=${startPlan.positionMs}, elapsedMs=${msSince(requestStarted)}`,
        token,
      )
      const cached = await playCachedRemoteAudioCandidates(
        candidates,
        track.durationMs,
        startPlan.useCrossfade,
        request.transitionFadeOutMs,
        request.transitionFadeInMs,
        token,
        startPlan.positionMs,
      )
      if (!isCurrent()) return null
      if (!cached) {
        tracePlaybackUi(
          'cache_lookup_miss',
          track,
          `lookupMs=${msSince(cacheLookupStarted)}, elapsedMs=${msSince(requestStarted)}`,
          token,
        )
        return null
      }
      request.markLoadStartApplied(startPlan)
      describeCachedAudio(track, cached, qualityMemoryKey, isCurrent)
      tracePlaybackUi(
        'cache_lookup_hit',
        track,
        `quality=${cached.qualityKey}, durationMs=${cached.durationMs}, lookupMs=${msSince(cacheLookupStarted)}, elapsedMs=${msSince(requestStarted)}`,
        token,
      )
      return { dur: cached.durationMs, playedFromPlaybackCache: true, playingPreviewClip: false }
    } catch (error) {
      if (isCurrent()) log.warn('persistent cache unavailable, resolving online source:', error)
      return null
    }
  }

  function describeCachedAudio(
    track: TrackInfo, cached: CachedRemoteAudioResult, qualityMemoryKey: string, isCurrent: () => boolean,
  ): void {
    isPlayingFromCache.value = true
    audioInfo.value = {
      source: cached.source,
      qualityKey: cached.qualityKey,
      // 缓存命中也要展示纸面音质名 (最高/极高…), 不能只塞 raw key
      qualityLabel: qualityLabelFromKey(cached.source, cached.qualityKey),
      qualityOptions: qualityOptionsFromSource(cached.source),
      ...modAudio()?.describeQuality(track, cached.qualityKey),
    }
    // 缓存键是首选音质，实际写入的可能是降级流：换成记录下来的实际音质
    void recallPlayedQuality(qualityMemoryKey).then((played) => {
      // 查到之前可能已经暂停换了音质，这份缓存的参数就不再适用
      if (!played?.qualityKey || !isCurrent() || !isPlayingFromCache.value || !audioInfo.value) return
      audioInfo.value = {
        ...audioInfo.value,
        qualityKey: played.qualityKey,
        qualityLabel: qualityLabelFromKey(cached.source, played.qualityKey),
        codec: audioInfo.value.codec ?? played.codecLabel,
        bitrate: audioInfo.value.bitrate ?? played.bitrateKbps,
        mimeType: audioInfo.value.mimeType ?? played.mimeType,
      }
    })
  }

  const resolveFirstUrl = ({ request, purpose }: RemoteStart): Promise<PlaybackResolution> =>
    resolvePlaybackUrl(request.track, { forceRefresh: request.forceResolve, purpose })

  async function startOnline(
    start: RemoteStart, prefetched: ResolvedPlaybackSource | null, coldResolution: Promise<PlaybackResolution> | null,
  ): Promise<LoadedPlaybackSource | null> {
    const { track, token, requestStarted, isCurrent } = start.request
    const resolved = prefetched ?? await waitForUrl(start, coldResolution)
    tracePlaybackUi(
      'source_resolved',
      track,
      `quality=${resolved.qualityKey}, candidates=${resolved.candidateUrls?.length ?? 0}, elapsedMs=${msSince(requestStarted)}`,
      token,
    )
    if (!isCurrent()) return null
    if (!await mayPlay(start.request, resolved)) return null
    const played = await playWithRefresh(start, resolved)
    if (!played || !isCurrent()) return null
    rememberActualQuality(start.qualityMemoryKey, played.source)
    audioInfo.value = resolvedPlaybackAudioInfo(played.source)
    return {
      dur: played.dur, playedFromPlaybackCache: false, playingPreviewClip: isPreviewClip(played.source), notice: played.source.notice,
    }
  }

  async function waitForUrl(start: RemoteStart, coldResolution: Promise<PlaybackResolution> | null): Promise<ResolvedPlaybackSource> {
    const { track, token, requestStarted } = start.request
    const resolveStarted = performance.now()
    tracePlaybackUi(
      'source_resolve_wait',
      track,
      `parallel=${!!coldResolution}, elapsedMs=${msSince(requestStarted)}`,
      token,
    )
    const resolution = await (coldResolution ?? resolveFirstUrl(start))
    tracePlaybackUi(
      'source_resolve_returned',
      track,
      `type=${resolution.type}, resolveMs=${msSince(resolveStarted)}, elapsedMs=${msSince(requestStarted)}`,
      token,
    )
    if (resolution.type !== 'success') throw resolutionError(resolution)
    return resolution
  }

  /** 只有一段试听时先问模组，它不让放就抛出。`before` 是同一首歌刚放失败的那份，也是试听的话已经问过了 */
  async function mayPlay({ track, isCurrent }: PlaybackSourceRequest, source: ResolvedPlaybackSource, before?: ResolvedPlaybackSource): Promise<boolean> {
    if (isPreviewClip(source) && !(before && isPreviewClip(before))) await askAboutPreview(track, source)
    return isCurrent()
  }

  /** 放不出来时重新取一次地址 */
  async function playWithRefresh({ request, settings }: RemoteStart, resolved: ResolvedPlaybackSource): Promise<PlayedSource | null> {
    const { track, isCurrent } = request
    try {
      return await playResolvedSource(request, resolved)
    } catch (firstError) {
      if (!isCurrent()) return null
      // 账号、权限、文件不存在这类失败，马上再取一次地址也不会变
      const serverError = serverErrorCode(firstError)
      if (serverError && !isTransientServerError(serverError)) throw firstError
      playbackUrlResolver.invalidate(track, settings)
      // 换来的音源放不出来就先看平台自己的
      const refreshed = await resolvePlaybackUrl(track, { forceRefresh: true, purpose: 'refresh', modsFirst: resolved.source !== 'mod' })
      if (refreshed.type !== 'success') throw firstError
      return await mayPlay(request, refreshed, resolved) ? playRefreshed(request, refreshed) : null
    }
  }

  /** YouTube 的直链换过一次还是不行时改用 HLS */
  async function playRefreshed(request: PlaybackSourceRequest, refreshed: ResolvedPlaybackSource): Promise<PlayedSource | null> {
    const { track, isCurrent } = request
    try {
      return await playResolvedSource(request, refreshed)
    } catch (refreshError) {
      if (!isCurrent()) return null
      if (getPlaybackSourceKind(track) !== 'youtube' || refreshed.streamType === 'hls') throw refreshError
      const hls = await resolvePlaybackUrl(track, { forceRefresh: true, purpose: 'refresh', avoidDirect: true })
      if (hls.type !== 'success') throw refreshError
      return await mayPlay(request, hls, refreshed) ? playResolvedSource(request, hls) : null
    }
  }

  /** 依次试每个候选地址 */
  async function playResolvedSource(request: PlaybackSourceRequest, resolved: ResolvedPlaybackSource): Promise<PlayedSource | null> {
    const { track, token, requestStarted } = request
    let lastError: unknown = null
    const candidates = [resolved.url, ...resolved.candidateUrls]
      .filter((url, index, values) => values.indexOf(url) === index)
    for (const [candidateIndex, candidateUrl] of candidates.entries()) {
      if (!request.isCurrent()) return null
      const candidateStarted = performance.now()
      try {
        return await playCandidate(request, resolved, candidates, candidateIndex)
      } catch (error) {
        lastError = error
        // 被远端拒绝的直链在随后的强制解析里交回后端，作废它的令牌
        if (isForbiddenStreamError(error)) reportRejectedPlaybackStream(track, candidateUrl)
        if (resolved.source === 'mod') rejectModStream(track, candidateUrl, error)
        tracePlaybackUi(
          'backend_stream_failed',
          track,
          `candidate=${candidateIndex}, candidateMs=${msSince(candidateStarted)}, elapsedMs=${msSince(requestStarted)}, error=${summarizeLogError(error)}`,
          token,
        )
      }
    }
    throw lastError instanceof Error
      ? lastError
      : new Error(String(lastError || 'All playback candidates failed'))
  }

  async function playCandidate(
    request: PlaybackSourceRequest, resolved: ResolvedPlaybackSource, candidates: string[], candidateIndex: number,
  ): Promise<PlayedSource> {
    const { track, token, requestStarted } = request
    const candidateStarted = performance.now()
    const selected = selectPlaybackCandidate(resolved, candidateIndex)
    const startPlan = request.currentLoadStartPlan()
    tracePlaybackUi(
      'backend_stream_start',
      track,
      `candidate=${candidateIndex}, startMs=${startPlan.positionMs}, crossfade=${startPlan.useCrossfade}, elapsedMs=${msSince(requestStarted)}`,
      token,
    )
    const dur = await openCandidate(request, startPlan, candidates[candidateIndex], selected, playbackCacheWriteOptions(resolved, candidateIndex))
    if (request.isCurrent()) {
      const reachable = resolved.source === 'local' ? [] : candidates.slice(candidateIndex)
      currentStreamUrl.value = reachable[0] ?? null
      setResolvedStreamUrls(reachable)
      rememberStreamQualities(resolved)
      if (selected.biliVideoSkipTarget) applyResolvedBiliVideoSkipTarget(track, selected.biliVideoSkipTarget, token)
    }
    request.markLoadStartApplied(startPlan)
    tracePlaybackUi(
      'backend_stream_ready',
      track,
      `candidate=${candidateIndex}, durationMs=${dur}, candidateMs=${msSince(candidateStarted)}, elapsedMs=${msSince(requestStarted)}`,
      token,
    )
    return { dur, source: selected }
  }

  // 用指定音质重新播放当前曲目（保持进度）；暂停中不出声，继续时才换
  async function replayWithQuality() {
    const track = currentTrack.value
    if (!track) return
    const pos = positionMs.value
    // 用户自己换了音质，模组先前选的就不算了
    modAudio()?.forgetQuality()
    const sourceSettings = playbackSourceSettings()
    playbackPrefetchManager.clearForTrack(track, sourceSettings)
    playbackUrlResolver.invalidate(track, sourceSettings)
    playError.value = null
    // 正在播的歌已移出队列，选中的下一首还没装载过：轮到它时本来就按新音质解析，现在重播会提前跳过去
    if (queueSelectionNeedsPlayback.value) return
    // 装载完就会出声，先播再暂停总会漏出一小段
    if (!isPlaying.value && !isLoadingAudio.value) {
      switchQualityOnResume(track)
      return
    }
    resetUrlResolveTime()
    // 换音质只影响本机，一起听里没有控制权时也允许
    switchingQuality = true
    try {
      await play(track, 'local_safety', pos, true)
    } finally {
      switchingQuality = false
    }
    if (playError.value) {
      throw new Error(playError.value)
    }
  }

  return { loadPlaybackSource, replayWithQuality }
}

export async function playDownloadedFile(
  path: string,
  durationHintMs: number,
  useCrossfade: boolean,
  fadeOutMs: number,
  fadeInMs: number,
  requestGeneration: number,
  startPositionMs = 0,
): Promise<number> {
  if (useCrossfade) {
    return invoke<number>('crossfade_file', {
      path,
      durationHintMs,
      fadeOutMs,
      fadeInMs,
      requestGeneration,
    })
  }
  return invoke<number>('play_file', {
    path,
    durationHintMs,
    startPositionMs: Math.max(0, Math.round(startPositionMs)),
    requestGeneration,
  })
}

export async function playRemoteUrl(
  url: string,
  durationHintMs: number,
  useCrossfade: boolean,
  fadeOutMs: number,
  fadeInMs: number,
  requestGeneration: number,
  isCurrentRequest: () => boolean,
  startPositionMs = 0,
  cacheKey?: string,
  expectedContentLength?: number,
  expectedContentMd5?: string,
  streamType: 'direct' | 'hls' = 'direct',
): Promise<number> {
  const safeStartMs = Math.max(0, Math.round(startPositionMs))
  const cacheLimitBytes = playbackCacheLimitBytes()
  if (useCrossfade) {
    try {
      return await invoke<number>('crossfade_url_streaming', {
        url,
        durationHintMs,
        fadeOutMs,
        fadeInMs,
        cacheKey,
        cacheLimitBytes,
        expectedContentLength,
        expectedContentMd5,
        streamType,
        requestGeneration,
      })
    } catch (streamError) {
      if (!isCurrentRequest() || serverErrorCode(streamError)) throw streamError
      log.warn(
        'streaming playback failed, falling back to temp-file playback:',
        summarizeLogError(streamError),
      )
      return invoke<number>('crossfade_url_fast', {
        url,
        durationHintMs,
        fadeOutMs,
        fadeInMs,
        cacheKey,
        cacheLimitBytes,
        expectedContentLength,
        expectedContentMd5,
        streamType,
        requestGeneration,
      }).catch((fastError: unknown) => { throw keepForbiddenStreamError(streamError, fastError) })
    }
  }

  try {
    return await invoke<number>('play_url_streaming', {
      url,
      durationHintMs,
      startPositionMs: safeStartMs,
      cacheKey,
      cacheLimitBytes,
      expectedContentLength,
      expectedContentMd5,
      streamType,
      requestGeneration,
    })
  } catch (streamError) {
    // 服务器已经明确答复了失败，换成整文件下载只会再失败一次
    if (!isCurrentRequest() || serverErrorCode(streamError)) throw streamError
    log.warn(
      'streaming playback failed, falling back to temp-file playback:',
      summarizeLogError(streamError),
    )
    return invoke<number>('play_url_fast', {
      url,
      durationHintMs,
      startPositionMs: safeStartMs,
      cacheKey,
      cacheLimitBytes,
      expectedContentLength,
      expectedContentMd5,
      streamType,
      requestGeneration,
    }).catch((fastError: unknown) => { throw keepForbiddenStreamError(streamError, fastError) })
  }
}

interface CachedRemoteAudioResult {
  durationMs: number
  source: PlaybackSourceKind
  qualityKey: string
}

export async function playCachedRemoteAudioCandidates(
  candidates: PlaybackCacheReadCandidate[],
  durationHintMs: number,
  useCrossfade: boolean,
  fadeOutMs: number,
  fadeInMs: number,
  requestGeneration: number,
  startPositionMs = 0,
): Promise<CachedRemoteAudioResult | null> {
  if (candidates.length === 0) return null
  return invoke<CachedRemoteAudioResult | null>('play_cached_audio_candidates', {
    request: {
      candidates,
      durationHintMs,
      startPositionMs: Math.max(0, Math.round(startPositionMs)),
      useCrossfade,
      fadeOutMs,
      fadeInMs,
      cacheLimitBytes: playbackCacheLimitBytes(),
      requestGeneration,
    },
  })
}

function playbackCacheLimitBytes(): number {
  const settings = useSettingsStore()
  const cacheSizeMb = Math.min(
    MAX_MEDIA_CACHE_SIZE_MB,
    Math.max(MIN_MEDIA_CACHE_SIZE_MB, settings.maxCacheSize),
  )
  return Math.round(cacheSizeMb * 1024 * 1024)
}

/** 只有试听时说一声。模组写了自己的说明和按钮时用它的 */
export function showPlaybackNotice({ playingPreviewClip, notice }: { playingPreviewClip: boolean, notice?: PlaybackNotice }): void {
  if (!playingPreviewClip && !notice?.text) return
  useToastStore().show(notice?.text ?? i18n.global.t('player.playback_preview_only'), 'info', failureAction(notice?.action))
}
