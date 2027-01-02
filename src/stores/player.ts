import { defineStore } from 'pinia'
import { ref, shallowReactive, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { normalizePlaybackSpeed, normalizePlaybackPitch, useSettingsStore } from './settings'
import { useListenTogetherStore } from './listenTogether'
import { MAX_SHAREABLE_QUEUE_SIZE } from '@/stores/listenTogether/mapper'
import { useBiliVideoSkipStore } from './biliVideoSkip'
import {
  getPlaybackSourceKind, isDirectStreamUrl, isRemotePlaybackTrack, playbackUrlResolver,
} from '@/modules/playback/playbackSource'
import { PlaybackFailure } from '@/modules/playback/playbackFailure'
import { shouldRefreshUrlBeforeResume, shouldRefreshUrlBeforeSeek } from '@/modules/playback/youtubeSeekRefreshPolicy'
import { PlaybackStartupWatchdog } from '@/modules/playback/playbackPolicy'
import {
  isPlaybackSeekCompletionCurrent, loadedPlaybackTrackKey as playbackTrackKey, resolvePlaybackLoadStart, shouldDeferPlaybackSeek,
  type DeferredPlaybackSeek,
} from '@/modules/playback/playbackRequest'
import { resolvePlaybackTransition } from '@/modules/playback/playbackTransition'
import { createLogger } from '@/utils/logger'
import { DEFAULT_AUDIO_EFFECTS_SETTINGS, normalizeAudioEffectsSettings } from '@/modules/audioEffects/model'
import { summarizeLogError } from '@/utils/logSanitizer'
import type { AudioInfo } from '@/modules/playback/playbackAudioInfo'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { LyricLine, LyricWord, RepeatMode, TrackInfo } from '@/types/track'
import { planShuffleModeSteps, runShuffleModeSteps, type ShuffleButtonMode } from '@/modules/playback/heartbeat'
import {
  BiliSponsorBlockSession, BiliVideoSkipTracker, biliSponsorBlockTarget, intervalsForBiliVideoSkipPlayback, isBiliVideoSkipTrack,
  normalizeBiliVideoSkipTarget, resolveBiliVideoSkipBvid, resolveBiliVideoSkipCid, resolveBiliVideoSkipTarget,
  selectBiliVideoSkipOption, type BiliSponsorBlockSegment, type BiliVideoSkipTarget, type ResolvedBiliVideoTarget,
} from '@/modules/playback/biliVideoSkip'
import { trackPartId } from '@/modules/lyrics/lyricOffsetKey'
import { runPageWork } from '@/modules/persistence/pageWork'
import { createPlaybackDislikes } from './heartbeat/playbackDislikes'
import { createAudioEffects } from './player/audioEffects'
import { createAudioInfoReaders } from './player/audioInfo'
import { createCommandSource } from './player/commandSource'
import { createPlayerEvents } from './player/events'
import { createHeartbeat } from './player/heartbeat'
import { createAudioLevel, createProgressDisplay, createSlowLoadingFlag } from './player/playbackIndicators'
import { createPauseGuard } from './player/pauseGuard'
import { createPlayerPersistence } from './player/persistence'
import { createPositionFrames, easePosition, POSITION_SETTLED_MS } from './player/positionFrames'
import { createPlaybackPrefetch } from './player/prefetch'
import { createQueueEditing, createShuffleOrder } from './player/queueEditing'
import { announceResolvedPart, publishMediaMetadata } from './player/mediaMetadata'
import { createQueueNavigation } from './player/queueNavigation'
import { createSleepTimer } from './player/sleepTimer'
import {
  audioFilePathKey, claimPlaybackRequest, createPlaybackSourceLoader, downloadedTrackForPlayback, type AudioFileMutation,
  showPlaybackNotice,
} from './player/sourceLoader'
import { createStreamShare } from './player/streamShare'
import { tracePlaybackUi } from './player/trace'
import { lanTakeover } from './player/lanTakeover'
import { createLanAdoption, createLanRouting, effectivePlaybackRate } from './player/lanRouting'
import { createTrackEditing } from './player/trackEditing'
import { sendPause, sendResume } from './player/transport'
import { askBeforePlay, recordHistory, reportCompleted, reportFailed } from './mods/app/gates'
import { hasHook } from '@/modules/mods/hooks'
import { createTrayHandoff } from './player/trayHandoff'
import type { PendingSeekState, PlaybackCommandSource, PlayerCoreState, SeekCommandSnapshot, SeekOptions } from './player/types'

const log = createLogger('player')

// 类型与 normalizeTrack 已下沉到 types / modules，这里继续导出以兼容现有调用方
export type { AudioInfo, LyricLine, LyricWord, RepeatMode, TrackInfo }
export { normalizeTrack }
export type { AudioEffectsRuntimeStats, DecoderCapabilities, PlaybackCommandSource, SeekCommandSnapshot } from './player/types'
export { EQ_PRESETS } from '@/modules/audioEffects/eqPresets'
export { tracePlaybackUi }

export { displayAlbum } from '@/modules/library/albumDisplay'

// 播放位置插值状态（模块级，rAF 驱动）
let _interpAnchorMs = 0         // 上次后端报告的位置
let _interpAnchorTime = 0       // 对应的 performance.now() 锚点
let _interpRenderedMs = 0       // 上次渲染的插值位置
let _interpSpeed = 1.0          // 当前播放速度快照
let _interpIsPlaying = false    // 当前播放状态快照
let _interpDurationMs = 0       // 当前时长快照
let _interpLoopStarted = false  // rAF 循环是否已启动
let _interpLastTickTime = 0     // 上一帧 tick 的 performance.now()
const _interpFrames = createPositionFrames() // 决定下一次 tick 是下一帧还是睡到画面会变时
// 播放中后端位置与渲染值的偏差在此范围内只做平滑追赶，不硬跳；
// 硬跳的毫秒数在短歌上对应的像素位移更大，会让进度条明显一顿一顿
const POSITION_HARD_RESYNC_MS = 1500
const SEEK_EVENT_GUARD_MS = 900
const SEEK_SETTLE_TIMEOUT_MS = 4500
const SEEK_BACKWARD_TOLERANCE_MS = 600
const SEEK_FORWARD_TOLERANCE_MS = 1200
const POSITION_BACKWARD_TOLERANCE_MS = 250
// 回退超过该值视为时钟跳变（睡眠唤醒），强制重锚
const CLOCK_JUMP_BACKWARD_MS = 30_000

// playbackRequestToken 防竞态
let playbackRequestToken = Date.now() * 1000

// URL 过期检测 (10min)
let lastUrlResolveTime = 0
const URL_EXPIRY_MS = 10 * 60 * 1000

// Track End 去重
let lastTrackEndedId: string | null = null
let lastTrackEndedTime = 0
let lastTrackEndedRequestToken = -1

// 播放抽象层：解析缓存、预热仲裁、启动看门狗
// 看门狗还在等起播进度时，轻量模式不释放页面
const playbackStartupPending = ref(false)
const playbackStartupWatchdog = new PlaybackStartupWatchdog(pending => { playbackStartupPending.value = pending })

// 恢复后需重新加载标记
let _needsReload = false
/** 重新装载时要换新地址：暂停中跳转到旧地址读不了的位置 */
let _reloadNeedsFreshUrl = false
/** 选中的替代歌曲（见 queueSelectionNeedsPlayback）还没播就被拖到的起点；没拖过为 null */
let _replacementStart: { trackKey: string; positionMs: number } | null = null
// 装载收尾（应用加载中的拖动）时被暂停的那次请求；后端已经停下，收尾不能再把界面和看门狗当成播放中
let _pausedWhileLoading = -1
let _currentLoadedFromDownloadPath: string | null = null

export const usePlayerStore = defineStore('player', () => {
  const audioFileMutations = shallowReactive(new Map<string, AudioFileMutation>())

  function currentAudioFileMutation() {
    return [...audioFileMutations.values()].find(mutation =>
      mutation.trackId === currentTrack.value?.id && mutation.requestToken === playbackRequestToken)
  }
  const settings = useSettingsStore()
  const isPlaying = ref(false)
  const currentTrack = ref<TrackInfo | null>(null)
  const currentBiliVideoSkipTarget = ref<BiliVideoSkipTarget | null>(null)
  const biliVideoSkipTracker = new BiliVideoSkipTracker()
  let biliVideoSkipRequestToken = 0
  // 一起听期间不查也不跳社区片段（对齐 Android），离开房间后补查当前曲目
  const biliSponsorBlock = new BiliSponsorBlockSession(
    () => settings.biliSponsorBlockEnabled && !useListenTogetherStore().roomId,
    ({ bvid, cid, durationMs }) => invoke<BiliSponsorBlockSegment[]>('get_bili_sponsor_segments', { bvid, cid, durationMs }),
    error => log.warn('BilibiliSponsorBlock segment loading failed:', error),
  )
  const positionMs = ref(0)
  const durationMs = ref(0)
  const queue = ref<TrackInfo[]>([])
  const queueEpoch = ref(0)
  const queueIndex = ref(-1)
  const queueSelectionNeedsPlayback = ref(false)
  const nextQueueOffset = ref<0 | 1>(1)
  const repeatMode = ref<RepeatMode>('off')
  const shuffleEnabled = ref(false)
  const shuffleBag = ref<number[]>([])
  const shuffleHistory = ref<number[]>([])
  const shuffleFuture = ref<number[]>([])
  const volume = ref(settings.volume)
  const lyrics = ref<LyricLine[]>([])

  // 播放错误信息（供 UI 展示）
  const playError = ref<string | null>(null)
  // 是否正在加载音频（下载/解码中）
  const isLoadingAudio = ref(false)
  // 加载持续超过 1s 才置真, 供播放按钮转圈; 短加载不闪 spinner
  const isLoadingAudioSlow = createSlowLoadingFlag(isLoadingAudio)
  // 是否存在可见播放上下文；恢复态由 _needsReload 标记后端尚未装载
  const hasPlaybackSession = ref(false)

  // 当前音频质量信息
  const audioInfo = ref<AudioInfo | null>(null)
  const isPlayingFromDownload = ref(false)
  // 当前会话是否命中播放缓存 (非下载文件)
  const isPlayingFromCache = ref(false)

  const core: PlayerCoreState = {
    settings, isPlaying, currentTrack, positionMs, durationMs, queue, queueEpoch, queueIndex, queueSelectionNeedsPlayback,
    nextQueueOffset, repeatMode, shuffleEnabled, shuffleBag, shuffleHistory, shuffleFuture, volume, isLoadingAudio, hasPlaybackSession,
  }

  // 睡眠定时器
  const {
    sleepTimerMode, sleepTimerTotalMs, sleepRemainingSeconds,
    startSleepTimer, startSleepTimerEndOfTrack, startSleepTimerEndOfQueue, cancelSleepTimer,
  } = createSleepTimer(pause)

  const { audioLevel, beatImpulse } = createAudioLevel(isPlaying)
  const {
    interpolatedPositionMs, interpolatedProgress, progress, currentTimeFormatted, durationFormatted,
  } = createProgressDisplay(positionMs, durationMs)

  // seek 后忽略 position 事件的时间窗口
  let seekGuardUntil = 0
  // seek 后等待后端位置收敛，防止刚开播的旧 position 把进度条拉回去
  let pendingSeek: PendingSeekState | null = null
  const lastSeekCommand = ref<SeekCommandSnapshot>({
    seq: 0,
    positionMs: 0,
    source: 'local',
    requestGeneration: 0,
  })
  let loadedPlaybackRequestToken = 0
  // 队列选中项可能先于音频变更，记录后端时长实际属于哪首歌
  const loadedPlaybackTrackKey = ref<string | null>(null)
  let deferredPlaybackSeek: DeferredPlaybackSeek | null = null
  let _speedInvokeTimer: ReturnType<typeof setTimeout> | null = null
  let _pitchInvokeTimer: ReturnType<typeof setTimeout> | null = null

  /** 供拆出的切片判断异步结果是否过期；核心流程直接比较 playbackRequestToken */
  function isCurrentRequest(token: number) {
    return token === playbackRequestToken
  }

  const { clearPauseGuard, freezeRenderedPosition, normalizePositionAfterPause } =
    createPauseGuard(currentRenderedPosition, setRenderedPosition)
  const {
    lastCommandSource, lastCommandSequence, markCommandSource, blockedByListenTogether,
    internalFollowUpSource, blocksLocalSongInRoom, songsForRoom, isRemoteSyncGuardActive,
  } = createCommandSource(currentTrack)
  const { rebuildShuffleBag, shiftShuffleIndicesForPlayNext, shiftShuffleIndicesForRemove } = createShuffleOrder(core)
  const {
    flushPlayerState, flushForTray, stateForReload, savePlayerState, loadPlayerState, maybePersistProgress,
    persistLongFormProgress, persistCurrentLongFormProgress, rememberedLongFormStart,
  } = createPlayerPersistence({
    ...core, currentRenderedPosition, selectedTrackPosition, setRenderedPosition, rebuildShuffleBag,
    markNeedsReload: needsReload => { _needsReload = needsReload },
  })
  const playbackDislikes = createPlaybackDislikes(core)
  const {
    dislikeRevision, blocks: isDisliked, blockedKeys: dislikedKeys, queueSkips, indexAhead, remainingInQueue, settleDislikes, recordQueueEnd,
  } = playbackDislikes
  const {
    playbackSourceSettings, replacePlaybackDemand, nextPrefetchTracks, maybePrefetchNext,
    prefetchIntent, prefetchPlaybackTracks, takePrefetchedPlaybackUrl, hasCompleteCachedAudio,
  } = createPlaybackPrefetch({ ...core, ...playbackDislikes })
  const {
    heartbeatEnabled, heartbeatAvailable, heartbeatSearching, setHeartbeatEnabled, turnOffHeartbeatBeforeShuffle,
    releaseHeartbeatOwnership, forgetHeartbeatTrack, clearHeartbeatInsertedSongs, restoreHeartbeatState,
    heartbeatSession, isHeartbeatInserted,
  } = createHeartbeat({ ...core, ...playbackDislikes, savePlayerState, maybePrefetchNext })
  // 拦着的歌变了，已经预取的下一首要重新对准
  watch(dislikeRevision, maybePrefetchNext)
  const {
    currentStreamUrl, setResolvedStreamUrls, rememberStreamQualities,
    getCurrentStreamUrl, getCurrentStreamUrls, resolveShareableStreamUrls,
  } = createStreamShare(currentTrack, playbackSourceSettings)
  const { resetDecodedAudioInfo, readLocalAudioInfo, readPlaybackAudioInfo } = createAudioInfoReaders({
    audioInfo, hasPlaybackSession, isLoadingAudio, isCurrentRequest,
    isLoadedRequest: token => token === loadedPlaybackRequestToken,
    needsReload: () => _needsReload,
  })
  const {
    next: nextLocal, previous: previousLocal, toggleShuffle: toggleShuffleOrder, pendingReplayIndex,
    addToQueueNext: insertQueueNext, addTracksToQueueNext: insertTracksNext, discardSupersededReplay,
    schedulePlaybackStartupWatchdog, resetPlaybackFailures, confirmPlaybackProgress, handlePlaybackFailure,
    recoverStalledPlayback,
  } = createQueueNavigation({
    ...core, ...playbackDislikes, play, pause, seekTo, markCommandSource, blockedByListenTogether, internalFollowUpSource,
    rebuildShuffleBag, shiftShuffleIndicesForPlayNext, shiftShuffleIndicesForRemove, savePlayerState,
    currentRenderedPosition, renewStreamOnResume, isCurrentRequest, playbackStartupWatchdog,
  })
  const {
    queueDisplayIndices, queueDisplayCurrentIndex, createTrackCommit,
    toggleRepeatMode: toggleRepeatModeLocal, playMode, cyclePlayMode: cyclePlayModeLocal,
    applyListenTogetherPlaybackMode, localPlaylistIdFor, localPlaylistSourceAccess,
    playAll: replaceQueueAndPlay, shufflePlay: shuffleQueueAndPlay, playQueueItem: playQueueItemLocal,
    addToQueueEnd: appendToQueue, moveQueueItem: moveQueueItemLocal, rearrangeQueue,
    removeFromQueue: removeQueueItem, clearQueue: clearQueueItems,
  } = createQueueEditing({
    ...core, ...playbackDislikes, play, pause, savePlayerState, maybePrefetchNext, blockedByListenTogether, blocksLocalSongInRoom,
    rebuildShuffleBag, shiftShuffleIndicesForRemove, toggleShuffle: toggleShuffleLocal,
  })

  /** 随机与心动互斥：任何入口开随机前都先关心动（对齐 Android turnOffHeartbeatBeforeShuffle） */
  async function toggleShuffleLocal() {
    if (!shuffleEnabled.value) turnOffHeartbeatBeforeShuffle()
    await toggleShuffleOrder()
  }

  function playAllLocal(...args: Parameters<typeof replaceQueueAndPlay>) {
    const started = replaceQueueAndPlay(...args)
    if (started) clearHeartbeatInsertedSongs()
    return started
  }

  /** 歌单「随机播放」也是开随机的入口，心动要先关；队列整体替换，不必还原 */
  function shufflePlayLocal(...args: Parameters<typeof shuffleQueueAndPlay>) {
    const started = shuffleQueueAndPlay(...args)
    if (started && heartbeatEnabled.value) setHeartbeatEnabled(false, { restoreQueue: false })
    return started
  }

  /** 房主切歌后的几秒里队列变化不会自动上报，自己加的歌要直接发出去，否则下一份房间状态会把它冲掉 */
  function tellRoomAboutQueue(before: TrackInfo[]) {
    if (queue.value.length === before.length && queue.value.every((track, index) => track === before[index])) return
    useListenTogetherStore().reportQueueReorder()
  }

  function addToQueueNextLocal(track: TrackInfo) {
    releaseHeartbeatOwnership([track], { playNext: true })
    const selected = currentTrack.value
    const before = [...queue.value]
    insertQueueNext(track)
    tellRoomAboutQueue(before)
    if (currentTrack.value !== selected) showUnplayedSelection()
  }

  /** 清空队列后还在播放的那首也算有歌在放 */
  const nothingToPlay = () => !currentTrack.value && queue.value.length === 0

  /** 和队列里已经有歌时一样，随机播放也照选的先后放完这一批 */
  function playInOrder(tracks: TrackInfo[]): boolean {
    if (!playAllLocal(tracks)) return false
    if (shuffleEnabled.value) {
      shuffleBag.value = []
      shuffleFuture.value = tracks.map((_, index) => index).slice(queueIndex.value + 1).reverse()
    }
    return true
  }

  async function addTracksToQueueNextLocal(tracks: TrackInfo[]) {
    if (blockedByListenTogether('local')) return null
    const songs = songsForRoom(tracks)
    const refused = tracks.length - songs.length
    const limit = useListenTogetherStore().roomId ? MAX_SHAREABLE_QUEUE_SIZE : undefined
    if (nothingToPlay() && songs.length > 0) {
      const started = songs.slice(0, limit)
      return playInOrder(started) ? { added: started.length, refused: tracks.length - started.length } : null
    }
    releaseHeartbeatOwnership(songs, { playNext: true })
    const selected = currentTrack.value
    const before = [...queue.value]
    const { added, full } = insertTracksNext(songs, limit)
    tellRoomAboutQueue(before)
    if (currentTrack.value !== selected) showUnplayedSelection()
    return { added, refused: refused + full }
  }

  function addToQueueEndLocal(track: TrackInfo) {
    releaseHeartbeatOwnership([track])
    appendToQueue(track)
  }

  function removeFromQueueLocal(index: number) {
    const track = queue.value[index]
    if (track) forgetHeartbeatTrack(track)
    const selected = currentTrack.value
    if (index === queueIndex.value) _replacementStart = null
    removeQueueItem(index)
    if (currentTrack.value !== selected) showUnplayedSelection()
  }

  /** 选中的换成了还没播过的歌、后端又没装着上一首时，留下的进度和时长不属于任何歌 */
  function showUnplayedSelection() {
    if (!queueSelectionNeedsPlayback.value || !_needsReload || isPlaying.value) return
    durationMs.value = currentTrack.value?.durationMs ?? 0
    setRenderedPosition(0)
  }

  function clearQueueLocal() {
    const session = heartbeatSession()
    clearHeartbeatInsertedSongs()
    const undo = clearQueueItems()
    return () => {
      if (undo() && session.enabled && heartbeatEnabled.value) restoreHeartbeatState(session)
    }
  }

  // 局域网一起听接管期间，队列与切歌操作都转成房间请求（见 player/lanRouting）
  const {
    next, previous, addToQueueNext, addTracksToQueueNext, addToQueueEnd, playAll, shufflePlay, playQueueItem, moveQueueItem,
    removeFromQueue, clearQueue, toggleRepeatMode, toggleShuffle, cyclePlayMode,
  } = createLanRouting({
    next: nextLocal, previous: previousLocal, addToQueueNext: addToQueueNextLocal, addToQueueEnd: addToQueueEndLocal,
    addTracksToQueueNext: addTracksToQueueNextLocal,
    playAll: playAllLocal, shufflePlay: shufflePlayLocal, playQueueItem: playQueueItemLocal,
    moveQueueItem: moveQueueItemLocal, removeFromQueue: removeFromQueueLocal, clearQueue: clearQueueLocal,
    toggleRepeatMode: toggleRepeatModeLocal, toggleShuffle: toggleShuffleLocal, cyclePlayMode: cyclePlayModeLocal,
  }, { repeatMode, shuffleEnabled })

  /** 随机键三档（默认 / 随机 / 心动）按计划顺序改两个开关，按钮看到的就是实际生效的 */
  async function applyShuffleButtonMode(target: ShuffleButtonMode) {
    await runShuffleModeSteps(planShuffleModeSteps(target, shuffleEnabled.value, heartbeatEnabled.value), {
      setHeartbeat: setHeartbeatEnabled,
      // 走路由后的入口：局域网房间里随机由房间决定；计划已先关心动，本地的关心动这里是空操作
      setShuffle: enabled => shuffleEnabled.value === enabled ? Promise.resolve() : toggleShuffle(),
    })
  }
  const {
    updateCurrentTrackInfo, saveCustomTrackInfo, patchCurrentTrackSyncPayload, restoreOriginalTrackInfo, hasOriginalTrackInfo, relabelTracks,
  } = createTrackEditing(currentTrack, queue, queueIndex)
  const { loadPlaybackSource, replayWithQuality } = createPlaybackSourceLoader({
    currentTrack, positionMs, isPlaying, isLoadingAudio, queueSelectionNeedsPlayback, play, switchQualityOnResume,
    playError, audioInfo, isPlayingFromDownload, isPlayingFromCache, currentStreamUrl, audioFileMutations,
    setLoadedFromDownloadPath: path => { _currentLoadedFromDownloadPath = path },
    resetUrlResolveTime: () => { lastUrlResolveTime = 0 },
    setResolvedStreamUrls, rememberStreamQualities, resetDecodedAudioInfo, readLocalAudioInfo,
    applyResolvedBiliVideoSkipTarget, takePrefetchedPlaybackUrl, playbackSourceSettings, hasCompleteCachedAudio,
    currentRequestGeneration: () => playbackRequestToken,
  })
  const { initEvents, nativeTrackEndCount, nativeTrackEndPositionMs } = createPlayerEvents({
    currentTrack, currentStreamUrl, isPlaying, audioLevel, beatImpulse, isCurrentRequest,
    isLoadedRequest: token => token === loadedPlaybackRequestToken,
    lastCommandSequence: () => lastCommandSequence.value,
    markNeedsReload: () => { _needsReload = !!currentTrack.value },
    isAwaitingFreshUrl: () => _reloadNeedsFreshUrl && !isPlaying.value,
    hasPendingSeek: () => pendingSeek !== null,
    isWithinSeekGuard: () => Date.now() < seekGuardUntil,
    isInterpolating: () => _interpIsPlaying,
    _startInterpolationLoop, shouldAcceptPositionAfterSeek, normalizePositionAfterPause,
    commitBackendPosition: (nextPositionMs, nextDurationMs) => {
      confirmPlaybackProgress(nextPositionMs)
      commitBackendPosition(nextPositionMs, nextDurationMs)
    },
    maybeAutoSkipBiliVideoInterval, maybePersistProgress, recoverStalledPlayback, handleTrackEnded,
    resume, pause, togglePlayPause, next, previous, seekTo,
    adoptVolume: level => adoptVolume(level),
  })

  function commitBackendPosition(nextPositionMs: number, nextDurationMs?: number, forceRendered = false) {
    const safeDurationMs = nextDurationMs || durationMs.value || currentTrack.value?.durationMs || 0
    const safePositionMs = safeDurationMs > 0
      ? Math.min(Math.max(0, nextPositionMs), safeDurationMs)
      : Math.max(0, nextPositionMs)

    if (typeof nextDurationMs === 'number' && nextDurationMs > 0) {
      durationMs.value = nextDurationMs
    }

    _catchUpRenderedPosition()
    const renderedMs = clampPlaybackPosition(_interpRenderedMs)
    // 偏差大到要追赶、停住或硬跳时不能接着睡
    if (Math.abs(safePositionMs - renderedMs) > POSITION_SETTLED_MS) _interpFrames.wake()
    // 后端位置比渲染值回退超过 30s 视为时钟跳变（睡眠唤醒后 performance.now 大跳
    // 把渲染值冲到曲末），此时必须强制重锚而非忽略，否则进度永久卡死
    const isClockJump = _interpIsPlaying && !forceRendered
      && renderedMs - safePositionMs > CLOCK_JUMP_BACKWARD_MS
    // 倍速播放时后端时钟与插值都应按速度前进；仍拒绝明显回跳
    if (_interpIsPlaying && !forceRendered && !isClockJump
      && safePositionMs < renderedMs - POSITION_BACKWARD_TOLERANCE_MS) {
      // 后端在缓冲（时钟停了）而插值还在走：渲染值不往回拉，但锚点要跟上后端，
      // 插值随之停住、等声音追上再走；只丢弃事件的话锚点不动，歌词会按累计卡顿时长永久领先
      positionMs.value = safePositionMs
      _interpAnchorMs = safePositionMs
      _interpAnchorTime = performance.now()
      return
    }

    positionMs.value = safePositionMs
    _interpAnchorMs = safePositionMs
    _interpAnchorTime = performance.now()
    _interpDurationMs = Math.max(durationMs.value || _interpDurationMs, safePositionMs)
    // 播放中也允许后端时钟校准插值，保证歌词与倍速同步
    if (!_interpIsPlaying || forceRendered || isClockJump
      || Math.abs(safePositionMs - renderedMs) > POSITION_HARD_RESYNC_MS) {
      _interpRenderedMs = safePositionMs
      interpolatedPositionMs.value = safePositionMs
    }
    // 播放中位置事件到达即确保插值循环在跑（停表后的兜底重启点）
    if (_interpIsPlaying && !_interpLoopStarted) _startInterpolationLoop()
  }

  function clampPlaybackPosition(position: number, durationOverride?: number): number {
    const safeDurationMs = durationOverride && durationOverride > 0
      ? durationOverride
      : durationMs.value || currentTrack.value?.durationMs || _interpDurationMs || 0
    const safePositionMs = Number.isFinite(position) ? Math.max(0, Math.round(position)) : 0
    return safeDurationMs > 0 ? Math.min(safePositionMs, safeDurationMs) : safePositionMs
  }

  function armPendingSeek(targetMs: number): void {
    const now = Date.now()
    pendingSeek = {
      targetMs,
      issuedAt: now,
      expiresAt: now + SEEK_SETTLE_TIMEOUT_MS,
    }
    seekGuardUntil = now + SEEK_EVENT_GUARD_MS
    // 停表状态下发起 seek 也要恢复插值循环，等待后端确认
    _startInterpolationLoop()
  }

  function currentRenderedPosition(): number {
    _wakeInterpolation()
    return clampPlaybackPosition(_interpRenderedMs || interpolatedPositionMs.value || positionMs.value)
  }

  /** 用户给替代歌曲拖的起点；「下一首播放」会把选中的换成别的歌，那时不能沿用 */
  function replacementStartMs(): number | null {
    const track = currentTrack.value
    return track && _replacementStart?.trackKey === playbackTrackKey(track) ? _replacementStart.positionMs : null
  }

  /** 选中曲目自己的进度：正在播放的歌被移出队列后，显示的进度仍属于它，不属于选中的下一首 */
  function selectedTrackPosition(): number {
    return queueSelectionNeedsPlayback.value ? replacementStartMs() ?? 0 : currentRenderedPosition()
  }

  function setRenderedPosition(position: number, durationOverride?: number): number {
    _wakeInterpolation()
    const safePositionMs = clampPlaybackPosition(position, durationOverride)
    positionMs.value = safePositionMs
    _interpAnchorMs = safePositionMs
    _interpAnchorTime = performance.now()
    _interpRenderedMs = safePositionMs
    _interpDurationMs = Math.max(
      durationOverride || durationMs.value || currentTrack.value?.durationMs || _interpDurationMs,
      safePositionMs,
    )
    interpolatedPositionMs.value = safePositionMs
    return safePositionMs
  }

  function markOptimisticSeek(
    targetMs: number,
    commandSource: PlaybackCommandSource,
    options: { bumpSeq?: boolean; durationMs?: number; fromPlaybackStart?: boolean } = {},
  ): number {
    const safeTargetMs = setRenderedPosition(targetMs, options.durationMs)
    lastSeekCommand.value = {
      seq: options.bumpSeq === false ? lastSeekCommand.value.seq : lastSeekCommand.value.seq + 1,
      positionMs: safeTargetMs,
      source: commandSource,
      requestGeneration: playbackRequestToken,
      fromPlaybackStart: options.fromPlaybackStart === true,
    }
    clearPauseGuard()
    armPendingSeek(safeTargetMs)
    return safeTargetMs
  }

  function startInterpolationFromRenderedPosition(): void {
    const startMs = setRenderedPosition(currentRenderedPosition())
    _interpAnchorMs = startMs
    _interpAnchorTime = performance.now()
    _interpRenderedMs = startMs
    _interpSpeed = effectivePlaybackSpeed()
    _interpIsPlaying = true
    clearPauseGuard()
    // 从暂停停表状态恢复播放时重启插值循环
    _startInterpolationLoop()
  }

  function shouldAcceptPositionAfterSeek(nextPositionMs: number, nextDurationMs?: number): boolean {
    if (!pendingSeek) return true

    const now = Date.now()
    if (now >= pendingSeek.expiresAt) {
      pendingSeek.expiresAt = now + SEEK_SETTLE_TIMEOUT_MS
      seekGuardUntil = 0
    }

    const elapsedMs = Math.max(0, now - pendingSeek.issuedAt)
    const speed = _interpIsPlaying ? Math.max(0.1, effectivePlaybackSpeed() || _interpSpeed || 1) : 0
    const durationLimit = nextDurationMs || durationMs.value || currentTrack.value?.durationMs || 0
    const lowerBound = Math.max(0, pendingSeek.targetMs - SEEK_BACKWARD_TOLERANCE_MS)
    const upperCandidate = pendingSeek.targetMs + elapsedMs * speed + SEEK_FORWARD_TOLERANCE_MS
    const upperBound = durationLimit > 0 ? Math.min(durationLimit, upperCandidate) : upperCandidate
    const accepted = nextPositionMs >= lowerBound && nextPositionMs <= upperBound
    if (accepted) {
      pendingSeek = null
      seekGuardUntil = 0
    }
    return accepted
  }

  /// 此刻的播放位置，按插值锚点现算
  ///
  /// interpolatedPositionMs 由 rAF 推进，窗口最小化后页面不可见、rAF 暂停，它会停在最后一帧；
  /// 桌面歌词这类窗口不可见时仍要跟着走的地方用这个。
  function livePositionMs(): number {
    if (pendingSeek) return Math.round(pendingSeek.targetMs)
    if (!_interpIsPlaying) return Math.round(_interpRenderedMs)
    const predicted = _interpAnchorMs + (performance.now() - _interpAnchorTime) * _interpSpeed
    const clamped = Math.max(0, Math.min(predicted, _interpDurationMs))
    return Math.round(Math.max(_interpRenderedMs, clamped))
  }

  // seek 待确认时播放状态不变，但进度时钟必须和主窗口一起停在目标位置
  function isPlaybackClockAdvancing(): boolean {
    return _interpIsPlaying && !pendingSeek
  }

  /** 循环睡着时渲染位置停在上一次 tick；读它之前先推进到现在 */
  function _catchUpRenderedPosition(): void {
    if (!_interpFrames.sleeping()) return
    const now = performance.now()
    if (_interpIsPlaying) {
      const sleptMs = (now - _interpLastTickTime) * _interpSpeed
      _interpRenderedMs = Math.min(_interpRenderedMs + sleptMs, Math.max(_interpRenderedMs, _interpDurationMs))
    }
    _interpLastTickTime = now
  }

  /** 改写渲染位置、锚点或速度之前调用：结清睡着的这段时间，并在下一帧重新安排 */
  function _wakeInterpolation(): void {
    _catchUpRenderedPosition()
    _interpFrames.wake()
  }

  /** 按需启动插值循环：暂停且无待确认 seek 时自动停表，状态恢复时重启；睡着时立即唤醒 */
  function _startInterpolationLoop() {
    if (_interpLoopStarted) {
      _wakeInterpolation()
      return
    }
    _interpLoopStarted = true
    _interpLastTickTime = 0
    let slept = false

    function tick() {
      // 空闲（未播放且无 pendingSeek）时渲染一次最终位置后停表，避免常驻逐帧唤醒
      if (!_interpIsPlaying && !pendingSeek) {
        interpolatedPositionMs.value = Math.round(_interpRenderedMs)
        _interpLoopStarted = false
        return
      }

      const now = performance.now()
      const dt = _interpLastTickTime ? now - _interpLastTickTime : 0
      _interpLastTickTime = now

      // seek 等待后端确认期间冻结进度条，避免「seek 完成仍空转」
      if (pendingSeek) {
        interpolatedPositionMs.value = Math.round(pendingSeek.targetMs)
        _interpRenderedMs = pendingSeek.targetMs
        _interpAnchorMs = pendingSeek.targetMs
        _interpAnchorTime = now
        requestAnimationFrame(tick)
        return
      }

      const predicted = _interpAnchorMs + (now - _interpAnchorTime) * _interpSpeed
      const clamped = Math.max(0, Math.min(predicted, _interpDurationMs))

      const eased = easePosition(_interpRenderedMs, clamped, dt, _interpSpeed, slept)
      _interpRenderedMs = Math.min(eased.positionMs, Math.max(_interpRenderedMs, _interpDurationMs))

      interpolatedPositionMs.value = Math.round(_interpRenderedMs)
      if (eased.settled) _interpFrames.next(tick, _interpRenderedMs, _interpSpeed)
      else requestAnimationFrame(tick)
      slept = _interpFrames.sleeping()
    }

    requestAnimationFrame(tick)
  }

  function prepareBiliVideoSkipTrack(track: TrackInfo, requestGeneration: number) {
    biliVideoSkipRequestToken = requestGeneration
    currentBiliVideoSkipTarget.value = resolveBiliVideoSkipTarget(track)
    biliVideoSkipTracker.reset()
    const storedTarget = isBiliVideoSkipTrack(track) ? currentBiliVideoSkipTarget.value : null
    biliSponsorBlock.prepare(track.id, requestGeneration, storedTarget && biliSponsorBlockTarget(storedTarget, track.durationMs))
    if (currentBiliVideoSkipTarget.value) return
    const bvid = resolveBiliVideoSkipBvid(track)
    if (!bvid) return
    // 缓存和下载会绕过取流解析，也要补全实际分 P 身份
    void invoke<(ResolvedBiliVideoTarget & { label?: string })[]>('get_bili_video_skip_targets', { bvid }).then(options => {
      if (requestGeneration !== playbackRequestToken || requestGeneration !== biliVideoSkipRequestToken
        || currentTrack.value?.id !== track.id || currentBiliVideoSkipTarget.value) return
      const option = selectBiliVideoSkipOption(options, track)
      const target = normalizeBiliVideoSkipTarget(option)
      if (!target || target.bvid !== bvid) return
      applyResolvedBiliVideoSkipTarget(track, { ...target, durationMs: option?.durationMs }, requestGeneration)
      maybeAutoSkipBiliVideoInterval(positionMs.value, durationMs.value)
    }).catch(error => {
      if (requestGeneration === playbackRequestToken) log.warn('Bilibili skip target resolution failed:', error)
    })
  }

  function applyResolvedBiliVideoSkipTarget(
    track: TrackInfo,
    target: ResolvedBiliVideoTarget,
    requestGeneration: number,
  ) {
    if (requestGeneration !== playbackRequestToken || requestGeneration !== biliVideoSkipRequestToken || track.id !== currentTrack.value?.id) return
    const normalized = normalizeBiliVideoSkipTarget(target)
    if (!normalized) return
    const previous = currentBiliVideoSkipTarget.value
    if (previous?.bvid !== normalized.bvid || previous.cid !== normalized.cid) biliVideoSkipTracker.reset()
    currentBiliVideoSkipTarget.value = normalized
    if (!isBiliVideoSkipTrack(track)) return
    biliSponsorBlock.resolve(track.id, requestGeneration, biliSponsorBlockTarget({ ...normalized, durationMs: target.durationMs }, track.durationMs))
    // 房间曲目身份来自权威状态，本机解析的 BV/CID 只用于当前播放
    if (useListenTogetherStore().roomId) return
    const knownAs = trackPartId(currentTrack.value)
    // 保存真正播放的分 P，缓存或下载播放时仍能恢复同一条区间规则
    track.album = `Bilibili|${normalized.cid}|${normalized.bvid}`
    if (track.syncPayload) {
      const sourceAudioId = track.syncPayload.audioId ?? track.syncPayload.audio_id
      const audioId = typeof sourceAudioId === 'string' && sourceAudioId.trim()
        ? sourceAudioId.trim()
        : typeof sourceAudioId === 'number' && Number.isSafeInteger(sourceAudioId) && sourceAudioId > 0
          ? String(sourceAudioId) : normalized.bvid
      track.syncPayload = {
        ...track.syncPayload,
        channelId: 'bilibili',
        audioId,
        subAudioId: String(normalized.cid),
        bvid: normalized.bvid,
        album: track.album,
      }
    }
    announceResolvedPart(currentTrack, knownAs, requestGeneration)
    savePlayerState()
  }

  function maybeAutoSkipBiliVideoInterval(currentPositionMs: number, currentDurationMs: number): boolean {
    const track = currentTrack.value
    if (!track || !isBiliVideoSkipTrack(track) || !isPlaying.value || isLoadingAudio.value || _needsReload || pendingSeek
      || biliVideoSkipRequestToken !== playbackRequestToken || loadedPlaybackRequestToken !== playbackRequestToken
      || useListenTogetherStore().roomId) return false
    const intervals = intervalsForBiliVideoSkipPlayback(
      useBiliVideoSkipStore().rules,
      currentBiliVideoSkipTarget.value,
      resolveBiliVideoSkipCid(track),
      resolveBiliVideoSkipBvid(track),
    )
    // 自定义区间优先，没有命中才看社区片段（对齐 Android PlaybackAutoSkipPolicy）
    const skipEndMs = biliVideoSkipTracker.nextSkipPosition(intervals, currentPositionMs, currentDurationMs)
      ?? biliSponsorBlock.nextSkipPosition(track.id, currentPositionMs, currentDurationMs)
    if (skipEndMs === null) return false
    if (currentDurationMs > 0 && skipEndMs >= currentDurationMs) {
      // 解码器不一定接受精确 EOF 跳转，曲尾区间复用正常结束时的循环和睡眠逻辑
      void handleTrackEnded().catch(error => log.warn('Bilibili interval advancement failed:', error))
    } else {
      void seekTo(skipEndMs, 'local_safety').catch(error => log.warn('Bilibili interval skip failed:', error))
    }
    return true
  }

  /**
   * @param allowRememberedPosition 用户点播时长音频从记住的位置继续；上一首/下一首、
   *   恢复会话等调用方传 false（对齐 Android allowRememberedLongFormPosition）
   */
  async function play(
    track: TrackInfo,
    commandSource: PlaybackCommandSource = 'local',
    startPositionMs = 0,
    forceResolve = false,
    allowRememberedPosition = true,
    requestedQueueIndex?: number,
    shuffleNavigation = false,
  ) {
    const lan = lanTakeover()
    if (lan) { lan.playTrack(track); return }
    if (blockedByListenTogether(commandSource) || blocksLocalSongInRoom(track, commandSource)) return
    const fileMutation = !isRemotePlaybackTrack(track) && audioFileMutations.get(audioFilePathKey(track.audioUrl))
    if (fileMutation) {
      const waitingToken = ++playbackRequestToken
      fileMutation.requestToken = waitingToken
      fileMutation.trackId = currentTrack.value?.id || track.id
      fileMutation.shouldResume = true
      fileMutation.positionMs = Math.max(0, Math.round(startPositionMs))
      playbackStartupWatchdog.cancel()
      await fileMutation.finished
      if (waitingToken === playbackRequestToken && fileMutation.shouldResume) {
        await play(track, commandSource, fileMutation.positionMs, forceResolve, allowRememberedPosition, requestedQueueIndex, shuffleNavigation)
      }
      return
    }
    // An internal reload of the same track keeps a queued replay; a different track
    // supersedes it.
    discardSupersededReplay(track.id)
    if (startPositionMs <= 0 && allowRememberedPosition && !forceResolve && commandSource === 'local') {
      startPositionMs = rememberedLongFormStart(track)
    }
    initEvents()
    markCommandSource(commandSource)
    const token = ++playbackRequestToken
    const isCurrent = () => token === playbackRequestToken
    _reloadNeedsFreshUrl = false
    prepareBiliVideoSkipTrack(track, token)
    const requestStarted = performance.now()
    tracePlaybackUi(
      'store_play_enter',
      track,
      `command=${commandSource}, startMs=${Math.max(0, Math.round(startPositionMs))}, force=${forceResolve}`,
      token,
    )
    const settings = useSettingsStore()
    // 换歌时一发起请求就静音上一首，新音源解析、缓冲再慢也不会卡着旧声音；切歌交叉淡化要让它继续出声。
    // 同一首歌重新请求（断流恢复、换地址、音质切换）时旧会话在新会话就绪前继续出声，避免一断一断
    const isTrackChange = !!currentTrack.value && currentTrack.value.id !== track.id
    const keepsPreviousAudible = !isTrackChange || (isPlaying.value
      && settings.crossfadeNext
      && Math.round(settings.crossfadeInDuration) > 0
      && Math.round(settings.crossfadeOutDuration) > 0)
    claimPlaybackRequest(track, token, keepsPreviousAudible, requestStarted, isCurrent)
    replacePlaybackDemand(track)
    playbackStartupWatchdog.cancel()
    const previousTrack = currentTrack.value
    if (previousTrack && (previousTrack.id !== track.id || previousTrack.album !== track.album)) {
      persistLongFormProgress(previousTrack, currentRenderedPosition())
    }
    // 直链只在本次请求确认有效时共享，切歌或强制刷新先清掉旧 URL
    currentStreamUrl.value = !forceResolve && isDirectStreamUrl(track.audioUrl)
      ? track.audioUrl.trim()
      : null
    setResolvedStreamUrls(currentStreamUrl.value ? [currentStreamUrl.value] : [])
    rememberStreamQualities(null)
    const wasPlayingBeforeSwitch = isPlaying.value
    const hadPlaybackSessionBeforeRequest = hasPlaybackSession.value
    const isSwitchingTrack = !!previousTrack && previousTrack.id !== track.id
    const requestedStartMs = startPositionMs > 1000
      ? track.durationMs > 0
        ? clampPlaybackPosition(startPositionMs, track.durationMs)
        : Math.max(0, Math.round(startPositionMs))
      : 0
    const { useOverlapCrossfade, wantsCrossfade, transitionFadeInMs, transitionFadeOutMs } =
      resolvePlaybackTransition(settings, wasPlayingBeforeSwitch, isSwitchingTrack, requestedStartMs)
    let appliedLoadSeekSeq: number | null = null
    let appliedLoadPositionMs = 0

    if (requestedStartMs > 0) {
      markOptimisticSeek(requestedStartMs, commandSource, { durationMs: track.durationMs, fromPlaybackStart: true })
      deferredPlaybackSeek = {
        requestGeneration: token,
        positionMs: requestedStartMs,
        seekSeq: lastSeekCommand.value.seq,
      }
    } else {
      deferredPlaybackSeek = null
      pendingSeek = null
      seekGuardUntil = 0
      setRenderedPosition(0, track.durationMs)
    }

    function currentLoadStartPlan() {
      const start = resolvePlaybackLoadStart(
        token,
        requestedStartMs,
        deferredPlaybackSeek,
      )
      return {
        ...start,
        useCrossfade: wantsCrossfade && start.positionMs === 0,
      }
    }

    function markLoadStartApplied(start: { positionMs: number; seekSeq: number | null }) {
      appliedLoadPositionMs = start.positionMs
      if (start.seekSeq !== null) appliedLoadSeekSeq = start.seekSeq
    }

    const commitTrack = createTrackCommit(track, requestedQueueIndex, shuffleNavigation, token)

    // 加入队列
    if (!queue.value.find(t => t.id === track.id)) {
      queue.value.push(track)
    }
    // 当前选择代表用户的最新播放意图，必须在任何异步解析前提交
    commitTrack()
    isLoadingAudio.value = true
    hasPlaybackSession.value = true
    // 网络和解码尚未完成时也保存用户的最新播放意图
    savePlayerState()
    // overlap-crossfade 切歌时旧会话仍在出声直到新会话淡入, 立即置 false 会让播放按钮
    // 闪示暂停态（PB-10）。此场景保持播放态, 仅非交叉淡入切歌才落 false
    if (!(useOverlapCrossfade && wasPlayingBeforeSwitch)) {
      isPlaying.value = false
      _interpIsPlaying = false
    }

    try {
      if (token !== playbackRequestToken) return
      // 模组可以不让放。跟着房间放的、断流后接着放的不问
      if (hasHook('player.beforePlay') && commandSource !== 'remote_sync' && !forceResolve) {
        await askBeforePlay(track)
        if (token !== playbackRequestToken) return
      }

      const loaded = await loadPlaybackSource({
        track, token, forceResolve, hadPlaybackSessionBeforeRequest, requestStarted,
        transitionFadeOutMs, transitionFadeInMs, currentLoadStartPlan, markLoadStartApplied, isCurrent,
      })
      if (!loaded) return
      const { dur, playedFromPlaybackCache } = loaded

      commitTrack()
      durationMs.value = dur || track.durationMs
      loadedPlaybackRequestToken = token
      loadedPlaybackTrackKey.value = playbackTrackKey(track)
      const deferredSeek = deferredPlaybackSeek?.requestGeneration === token
        ? deferredPlaybackSeek
        : null
      let deferredSeekFailed = false
      if (deferredSeek && deferredSeek.seekSeq !== appliedLoadSeekSeq) {
        try {
          await invoke<void>('seek', {
            positionMs: deferredSeek.positionMs,
            requestGeneration: token,
          })
          if (token !== playbackRequestToken) return
          if (isPlaybackSeekCompletionCurrent(
            token,
            playbackRequestToken,
            deferredSeek.seekSeq,
            lastSeekCommand.value.seq,
          )) {
            appliedLoadSeekSeq = deferredSeek.seekSeq
          }
        } catch (error) {
          if (isPlaybackSeekCompletionCurrent(
            token,
            playbackRequestToken,
            deferredSeek.seekSeq,
            lastSeekCommand.value.seq,
          )) {
            deferredSeekFailed = true
            pendingSeek = null
            seekGuardUntil = 0
            log.warn('deferred seek failed after media load:', error)
          }
        }
        // seek 失败也要等上几秒，期间可能已经换了歌
        if (token !== playbackRequestToken) return
      }
      if (deferredPlaybackSeek?.requestGeneration === token) {
        deferredPlaybackSeek = null
      }
      const startMs = !deferredSeekFailed
        && lastSeekCommand.value.requestGeneration === token
        ? clampPlaybackPosition(lastSeekCommand.value.positionMs)
        : clampPlaybackPosition(appliedLoadPositionMs)
      if (startMs > 0) {
        setRenderedPosition(startMs)
        armPendingSeek(startMs)
      } else {
        setRenderedPosition(0)
        pendingSeek = null
        seekGuardUntil = 0
        clearPauseGuard()
      }
      const pausedWhileLoading = _pausedWhileLoading === token
      isPlaying.value = !pausedWhileLoading
      hasPlaybackSession.value = true
      isLoadingAudio.value = false
      tracePlaybackUi(
        'session_committed',
        track,
        `durationMs=${durationMs.value}, startMs=${startMs}, totalMs=${Math.round(performance.now() - requestStarted)}`,
        token,
      )

      // 重置插值状态
      _wakeInterpolation()
      _interpAnchorMs = startMs
      _interpAnchorTime = performance.now()
      _interpRenderedMs = startMs
      _interpSpeed = effectivePlaybackSpeed()
      _interpIsPlaying = !pausedWhileLoading
      _interpDurationMs = durationMs.value
      _startInterpolationLoop()

      // 重置连续失败计数
      resetPlaybackFailures(track)
      showPlaybackNotice(loaded)
      // 记录 URL 解析时间（用于过期检测）
      if (playedFromPlaybackCache) {
        lastUrlResolveTime = 0
      } else if (!_currentLoadedFromDownloadPath) {
        lastUrlResolveTime = Date.now()
      }
      // 标记已加载（取消 restore 重载标记）
      _needsReload = false
      readPlaybackAudioInfo(token)

      // 记录播放历史
      // 跟随房间的远端同步不记历史；用户操作和自动推进都记
      if (commandSource !== 'remote_sync') recordHistory(track)

      // 持久化状态 + 预热下一首
      savePlayerState()
      maybePrefetchNext()
      if (!pausedWhileLoading) schedulePlaybackStartupWatchdog(token, track, startMs, commandSource)
      maybeAutoSkipBiliVideoInterval(startMs, durationMs.value)
    } catch (e) {
      if (token !== playbackRequestToken) return // 竞态过期请求，静默忽略

      playbackStartupWatchdog.cancel()

      if (deferredPlaybackSeek?.requestGeneration === token) {
        deferredPlaybackSeek = null
      }
      if (lastSeekCommand.value.requestGeneration === token) {
        pendingSeek = null
        seekGuardUntil = 0
      }

      const msg = e instanceof Error ? e.message : String(e)
      log.error('Play failed:', summarizeLogError(msg))
      tracePlaybackUi(
        'play_failed',
        track,
        `${summarizeLogError(msg)}, totalMs=${Math.round(performance.now() - requestStarted)}`,
        token,
      )
      playError.value = summarizeLogError(msg)
      isPlayingFromDownload.value = false
      isPlayingFromCache.value = false
      hasPlaybackSession.value = false
      // 后端装着的还是上一首（或什么都没有），再按播放要重新加载这首，不能直接继续
      _needsReload = !!currentTrack.value
      // crossfade 失败时旧后端会话可能仍在出声（PCM ring 最多 4s 已解码帧），
      // 一律回查后端真实状态决定 isPlaying，而非武断置 false。原 `!trackCommitted`
      // 条件恒为 false（commitTrack 在 try 前已置位），使该恢复分支永为死代码（PB-05）
      const shouldRestorePreviousPlaybackState = useOverlapCrossfade && wasPlayingBeforeSwitch
      if (shouldRestorePreviousPlaybackState) {
        try {
          const state = await invoke<{ is_playing?: boolean }>('get_player_state')
          if (token !== playbackRequestToken) return
          isPlaying.value = !!state?.is_playing
          _interpIsPlaying = isPlaying.value
        } catch {
          if (token !== playbackRequestToken) return
          isPlaying.value = true
          _interpIsPlaying = true
        }
        if (_interpIsPlaying) _startInterpolationLoop()
      } else {
        isPlaying.value = false
        _interpIsPlaying = false
      }
      isLoadingAudio.value = false

      reportFailed(track, e, msg)
      await handlePlaybackFailure(
        e instanceof PlaybackFailure ? e.reason : null, msg, commandSource, e instanceof PlaybackFailure ? e.details : undefined)
    }
  }

  /** 后端没有装着当前曲目（或装着的地址已不可用）：从显示的位置重新装载 */
  async function reloadCurrentTrack(track: TrackInfo, commandSource: PlaybackCommandSource) {
    // 原来那首已被移出队列，选中的是还没播过的替代歌曲：进度和换地址都是原来那首的，只认用户给它拖的起点
    if (queueSelectionNeedsPlayback.value) {
      const startMs = replacementStartMs()
      if (startMs === null) await play(track, commandSource)
      else await play(track, commandSource, startMs, false, false)
      return
    }
    const forceResolve = _reloadNeedsFreshUrl
    _needsReload = false
    await play(track, commandSource, positionMs.value, forceResolve, false)
  }

  /** 跳转要换新地址。正在播放就从目标位置重新起播；暂停中只记下目标，等用户继续时再装载，不能自己响起来 */
  function seekWithFreshUrl(track: TrackInfo, commandSource: PlaybackCommandSource, targetMs: number) {
    if (isPlaying.value || isLoadingAudio.value) {
      void play(track, commandSource, targetMs, true)
      return
    }
    renewStreamOnResume(track, targetMs)
  }

  /** 暂停中要换新地址：后端留着旧会话不动，用户继续时从 targetMs 重新装载 */
  function renewStreamOnResume(track: TrackInfo, targetMs: number) {
    _needsReload = true
    _reloadNeedsFreshUrl = true
    // 旧地址失效或音质不对，一起听的听众这时来要链接也不能给它，连同解析缓存里的一起作废
    playbackUrlResolver.invalidate(track, playbackSourceSettings())
    currentStreamUrl.value = null
    setResolvedStreamUrls([])
    pendingSeek = null
    seekGuardUntil = 0
    setRenderedPosition(targetMs)
    savePlayerState()
  }

  function switchQualityOnResume(track: TrackInfo) {
    // 局域网房间的音源由房间准备
    if (lanTakeover()) return
    renewStreamOnResume(track, positionMs.value)
    // 旧音质的参数不再适用，只留可选的音质；没有实际音质时界面显示刚选的那一档
    if (audioInfo.value) audioInfo.value = { source: audioInfo.value.source, qualityOptions: audioInfo.value.qualityOptions }
    isPlayingFromCache.value = false
  }

  async function togglePlayPause(commandSource: PlaybackCommandSource = 'local') {
    const lan = lanTakeover()
    if (lan) { lan.toggle(); return }
    if (blockedByListenTogether(commandSource)) return
    const mutation = currentAudioFileMutation()
    if (mutation) {
      markCommandSource(commandSource)
      mutation.shouldResume = !isPlaying.value
      isPlaying.value = mutation.shouldResume
      if (!mutation.shouldResume && !mutation.releasesCurrentPlayback) {
        _interpIsPlaying = false
        freezeRenderedPosition()
        await invoke('pause')
      }
      return
    }
    markCommandSource(commandSource)
    log.info('togglePlayPause:', { source: commandSource, wasPlaying: isPlaying.value, trackId: currentTrack.value?.id })
    if (isLoadingAudio.value && shouldDeferPlaybackSeek(
      playbackRequestToken,
      loadedPlaybackRequestToken,
    )) {
      await pause(commandSource)
      return
    }
    // 没有歌可放时翻成播放中，引擎不会发快照纠正，界面和托盘会一直当作在放歌
    if (!isPlaying.value && !currentTrack.value) return
    // 恢复后首次播放：需要重新加载曲目
    if (!isPlaying.value && currentTrack.value && _needsReload) {
      await reloadCurrentTrack(currentTrack.value, commandSource)
      return
    }

    // 乐观更新：立即翻转 UI 状态，消除 IPC 延迟感
    const previousPlaying = isPlaying.value
    const optimistic = !isPlaying.value
    isPlaying.value = optimistic
    _pausedWhileLoading = !optimistic && isLoadingAudio.value ? playbackRequestToken : -1
    if (optimistic) {
      startInterpolationFromRenderedPosition()
    } else {
      _interpIsPlaying = false
      freezeRenderedPosition()
      persistCurrentLongFormProgress()
    }

    try {
      if (optimistic) {
        await sendResume()
      } else {
        playbackStartupWatchdog.cancel()
        await sendPause()
      }
    } catch {
      isPlaying.value = previousPlaying
      if (previousPlaying) {
        startInterpolationFromRenderedPosition()
      } else {
        _interpIsPlaying = false
        freezeRenderedPosition()
      }
    }
  }

  async function pause(commandSource: PlaybackCommandSource = 'local') {
    const lan = lanTakeover()
    if (lan) { if (commandSource === 'local_safety') lan.suspend(); else lan.pause(); return }
    if (blockedByListenTogether(commandSource)) return
    const mutation = currentAudioFileMutation()
    if (mutation) {
      markCommandSource(commandSource)
      mutation.shouldResume = false
      isPlaying.value = false
      if (!mutation.releasesCurrentPlayback) {
        _interpIsPlaying = false
        freezeRenderedPosition()
        await invoke('pause')
      }
      return
    }
    markCommandSource(commandSource)
    playbackStartupWatchdog.cancel()
    // 乐观更新
    isPlaying.value = false
    _interpIsPlaying = false
    freezeRenderedPosition()
    persistCurrentLongFormProgress()
    if (isLoadingAudio.value && shouldDeferPlaybackSeek(
      playbackRequestToken,
      loadedPlaybackRequestToken,
    )) {
      const cancellationToken = ++playbackRequestToken
      deferredPlaybackSeek = null
      // 加载已取消，不会再有后端位置来确认加载中的拖动
      pendingSeek = null
      seekGuardUntil = 0
      isLoadingAudio.value = false
      hasPlaybackSession.value = false
      _needsReload = !!currentTrack.value
      replacePlaybackDemand(null)
      // 立即暂停旧会话输出：切歌加载中按暂停时，旧后端会话的 PCM ring（~4s 已解码帧）
      // 会继续出声而 UI 已显示暂停。fire-and-forget，不阻塞取消流程（PB-06）
      void invoke('pause').catch(() => {})
      try {
        await invoke<void>('begin_playback_request', {
          requestGeneration: cancellationToken,
          trackId: currentTrack.value?.id,
          source: currentTrack.value
            ? getPlaybackSourceKind(currentTrack.value) || currentTrack.value.source || 'local'
            : 'local',
        })
      } catch {
        // 预占只为让后端丢弃在途加载；本地请求已作废，失败无需回滚
      }
      savePlayerState()
      return
    }
    // 已经装好、还在应用加载中的拖动：装载收尾时据此保持暂停
    if (isLoadingAudio.value) _pausedWhileLoading = playbackRequestToken
    try {
      await sendPause()
    } catch {
      // 暂停是乐观更新，后端失败时界面保持暂停，与本地意图一致
    }
    savePlayerState()
  }

  async function resume(commandSource: PlaybackCommandSource = 'local') {
    const lan = lanTakeover()
    if (lan) { lan.resume(); return }
    if (blockedByListenTogether(commandSource)) return
    const mutation = currentAudioFileMutation()
    if (mutation) {
      markCommandSource(commandSource)
      mutation.shouldResume = true
      isPlaying.value = true
      return
    }
    markCommandSource(commandSource)
    if (!currentTrack.value) return
    if (isLoadingAudio.value && shouldDeferPlaybackSeek(
      playbackRequestToken,
      loadedPlaybackRequestToken,
    )) {
      return
    }

    if (_needsReload) {
      await reloadCurrentTrack(currentTrack.value, commandSource)
      return
    }

    // URL 过期检测（10min）：在线来源 URL 过期后需重新解析；
    // YouTube 另按地址本身判断（缺 PoToken、签名即将过期，对齐 Android shouldRefreshUrlBeforeResume）
    const isOnlineSource = isRemotePlaybackTrack(currentTrack.value)
    const youtubeNeedsRefresh = shouldRefreshUrlBeforeResume(
      getPlaybackSourceKind(currentTrack.value) === 'youtube',
      currentStreamUrl.value,
    )
    if (isOnlineSource && (youtubeNeedsRefresh || (lastUrlResolveTime > 0
      && Date.now() - lastUrlResolveTime > URL_EXPIRY_MS))) {
      // URL 已过期，重新解析
      await play(currentTrack.value, commandSource, currentRenderedPosition(), true)
      return
    }

    // 乐观更新
    _pausedWhileLoading = -1
    isPlaying.value = true
    startInterpolationFromRenderedPosition()
    try {
      await sendResume()
    } catch {
      // 恢复是乐观更新，后端失败时保留界面状态，由位置事件和启动看门狗兜底
    }
  }

  async function seekTo(
    ms: number,
    commandSource: PlaybackCommandSource = 'local',
    options: SeekOptions = {},
  ) {
    const lan = lanTakeover()
    if (lan) { lan.seek(ms); return }
    const refreshStream = options.refreshStream !== false
    if (blockedByListenTogether(commandSource)) return
    markCommandSource(commandSource)
    const roundedMs = Math.max(0, Math.round(ms))
    const maxSeekMs = durationMs.value || currentTrack.value?.durationMs || 0
    const posMs = maxSeekMs > 0 ? Math.min(roundedMs, maxSeekMs) : roundedMs
    const safePosMs = markOptimisticSeek(posMs, commandSource, { durationMs: maxSeekMs })
    const mutation = currentAudioFileMutation()
    if (mutation) {
      mutation.positionMs = safePosMs
      return
    }
    if (queueSelectionNeedsPlayback.value && _needsReload && currentTrack.value) {
      _replacementStart = { trackKey: playbackTrackKey(currentTrack.value), positionMs: safePosMs }
    }
    persistLongFormProgress(currentTrack.value, safePosMs)
    const seekSeq = lastSeekCommand.value.seq
    const requestGeneration = playbackRequestToken

    if (shouldDeferPlaybackSeek(requestGeneration, loadedPlaybackRequestToken)) {
      deferredPlaybackSeek = {
        requestGeneration,
        positionMs: safePosMs,
        seekSeq,
      }
      // 没有在加载（刚启动、加载被取消）时不会有后端位置来确认，等着只会让进度时钟空转
      if (!isLoadingAudio.value) pendingSeek = null
      return
    }
    // 已经在等继续时换地址：后端还停在旧位置，只更新目标
    if (_reloadNeedsFreshUrl && currentTrack.value) {
      seekWithFreshUrl(currentTrack.value, commandSource, safePosMs)
      return
    }

    // YouTube 直链缺 PoToken、快过期或无法按范围读取时，先换新地址再从目标位置起播（对齐 Android）；
    // 下方 403 的被动重解析保留为兜底
    const seekTrack = currentTrack.value
    if (refreshStream && seekTrack
      && shouldRefreshUrlBeforeSeek(getPlaybackSourceKind(seekTrack) === 'youtube', currentStreamUrl.value)) {
      log.info('Refreshing YouTube stream URL before seek')
      seekWithFreshUrl(seekTrack, commandSource, safePosMs)
      return
    }

    // 跳转途中暂停着换了音质：继续时从目标位置重新装载，旧会话跳没跳成都不再影响显示的位置
    const failureMatters = () => !_reloadNeedsFreshUrl && isPlaybackSeekCompletionCurrent(
      requestGeneration,
      playbackRequestToken,
      seekSeq,
      lastSeekCommand.value.seq,
    )

    // Fire-and-forget：不阻塞 UI，后端异步执行 seek。失败后的重新解析、回滚都在下面的回调里，完成前不能释放页面
    void runPageWork(() => invoke('seek', { positionMs: safePosMs, requestGeneration }).then(() => {
      if (!isPlaybackSeekCompletionCurrent(
        requestGeneration,
        playbackRequestToken,
        seekSeq,
        lastSeekCommand.value.seq,
      )) return
      // 后端确认后才钉死目标位置；失败时 catch 会回滚
      setRenderedPosition(safePosMs)
      // 暂停在开头时后端不推送位置，等不到确认，进度时钟会一直空转
      if (!isPlaying.value && safePosMs === 0) pendingSeek = null
      seekGuardUntil = Math.max(seekGuardUntil, Date.now() + SEEK_EVENT_GUARD_MS)
      // 长时间停留后跳转，之前的下一首预取可能已过期：跳转成功后重新预热（对齐 Android STATE_READY 重新预取）
      maybePrefetchNext()
    }).catch((e) => {
      if (!failureMatters()) return
      // 远端对目标区间返回 403（googlevideo 直链对远跳 range 的风控）：
      // 直链本身已不可用于该偏移，唯一出路是重新解析 URL 并从目标位置起播
      // （对齐 Android YouTubeSeekRefreshPolicy 的 seek 前刷新语义）
      const message = String((e as Error)?.message ?? e ?? '')
      if (refreshStream && message.includes('remote range request forbidden')
        && currentTrack.value && isRemotePlaybackTrack(currentTrack.value)) {
        log.warn('Seek hit forbidden range, re-resolving stream URL:', message)
        seekWithFreshUrl(currentTrack.value, commandSource, safePosMs)
        return
      }
      pendingSeek = null
      seekGuardUntil = 0
      // seek 失败：停止乐观插值，回到后端真实位置，避免「进度条在走但无声」
      _interpIsPlaying = isPlaying.value
      if (_interpIsPlaying) _startInterpolationLoop()
      log.error('Seek failed:', e)
      return invoke<{
        is_playing?: boolean
        position_ms?: number
        duration_ms?: number
      }>('get_player_state').then((state) => {
        if (!failureMatters()) return
        if (typeof state?.position_ms === 'number') {
          setRenderedPosition(state.position_ms, state.duration_ms)
        }
        if (typeof state?.is_playing === 'boolean') {
          isPlaying.value = state.is_playing
          _interpIsPlaying = state.is_playing
          if (_interpIsPlaying) _startInterpolationLoop()
        }
      }).catch(() => {})
    }))
  }

  /** 局域网房间里一首歌播完：睡眠定时等的就是它时，本机停下 */
  async function stopLanAtTrackEnd(lastInPlaylist: boolean) {
    if (sleepTimerMode.value !== 'end_of_track' && !(sleepTimerMode.value === 'end_of_queue' && lastInPlaylist)) return
    await pause('local_safety')
    cancelSleepTimer()
  }

  /**
   * 播放结束自动触发（对齐 Android handleTrackEnded）
   * - repeat_one: 重新播放当前
   * - repeat_all: next(force=true) 强制推进
   * - off: 还有下一首则推进，否则停止播放但保留队列
   */
  async function handleTrackEnded() {
    // 局域网房间由主控上报播完并决定下一首，本机不推进；是不是整个队列的末尾也以主控的通知为准
    if (lanTakeover()) return stopLanAtTrackEnd(false)
    const finishedRequestToken = playbackRequestToken
    // Track End 去重：200ms ticker 可能重复触发
    const trackId = currentTrack.value?.id ?? null
    if (trackId && trackId === lastTrackEndedId && finishedRequestToken === lastTrackEndedRequestToken
      && Date.now() - lastTrackEndedTime < 2000) {
      return
    }
    lastTrackEndedId = trackId
    lastTrackEndedTime = Date.now()
    lastTrackEndedRequestToken = finishedRequestToken
    // 播完即清掉记住的位置
    const finishedTrack = currentTrack.value
    if (finishedTrack) persistLongFormProgress(finishedTrack, Math.max(finishedTrack.durationMs || 0, durationMs.value))
    reportCompleted(finishedTrack, durationMs.value)

    // 一起听会话激活时听众不本地推进: 暂停并上报 TRACK_FINISHED, 由房主/服务端决定切歌,
    // 避免因流时长差异先于房主播完而反向拖动整个房间（LB-02/LT-08）。
    // 重连途中也一样：上报会走 HTTP 或在重连后补发（对齐 Android）
    const lt = useListenTogetherStore()
    if (lt.roomId && !lt.isController) {
      const finishedRoomId = lt.roomId
      await pause('remote_sync')
      // 暂停确认可能晚于切歌或换房，旧会话的结束通知不能推进新会话
      if (finishedRequestToken !== playbackRequestToken || lt.roomId !== finishedRoomId || lt.isController) return
      lt.reportTrackFinished(trackId)
      return
    }

    // 睡眠定时器；以下都是播放器自己的推进，不是用户操作
    // A queued replay of the current track is a valid reason to advance even at the
    // physical end of the queue with repeat off.
    const hasPendingReplay = !shuffleEnabled.value && pendingReplayIndex() >= 0
    // 与 next(false) 的判断一致：随机播放的未播池耗尽时它会直接返回，不能当作还有下一首
    const canAdvance = indexAhead() >= 0 || hasPendingReplay
    // 播放中清空队列后没有歌可循环，按顺序播放到底处理
    const repeatsQueue = repeatMode.value === 'all' && queue.value.length > 0
    if (sleepTimerMode.value === 'end_of_track') {
      await pause('local_safety')
      cancelSleepTimer()
      return
    }
    if (sleepTimerMode.value === 'end_of_queue') {
      if (!canAdvance && !repeatsQueue) {
        recordQueueEnd()
        await pause('local_safety')
        cancelSleepTimer()
        return
      }
    }

    if (repeatMode.value === 'one') {
      // 单曲循环：重新播放当前曲目
      if (currentTrack.value) {
        await play(currentTrack.value, 'local_safety')
      }
    } else if (repeatsQueue) {
      // 列表循环：强制推进到下一首（到末尾回到开头）
      await next(true, 'local_safety')
    } else {
      // 顺序播放：还有下一首则推进，否则停止
      if (canAdvance) {
        await next(false, 'local_safety')
      } else {
        // 停止播放但保留队列（对齐 Android stopPlaybackPreservingQueue）
        recordQueueEnd()
        await pause('local_safety')
        if (finishedRequestToken !== playbackRequestToken) return
        // 后端还停在曲尾：只把界面归零的话，再按播放会立刻又播完。
        // 暂停态下倒回开头，换新地址会直接起播，这里不允许
        await seekTo(0, 'local_safety', { refreshStream: false })
      }
    }
  }

  // 房间状态接管播放器显示（见 player/lanRouting）
  const { adoptLanPlayback } = createLanAdoption(core, {
    publishMetadata: track => publishMediaMetadata(track),
    setRenderedPosition: (position) => { setRenderedPosition(position) },
    commitBackendPosition: (position) => commitBackendPosition(position, undefined, true),
    adoptGeneration: (generation, trackKey) => {
      // 后端代际只增不减，较小的值来自已经过期的快照
      if (generation <= playbackRequestToken) return
      playbackRequestToken = generation
      loadedPlaybackRequestToken = generation
      _reloadNeedsFreshUrl = false
      loadedPlaybackTrackKey.value = trackKey
      // 上一代（本机播放）还没确认的 seek 不能拿来过滤房间推来的位置
      deferredPlaybackSeek = null
      pendingSeek = null
      seekGuardUntil = 0
    },
    markNeedsReload: (value) => { _needsReload = value },
    startClock: startInterpolationFromRenderedPosition,
    stopClock: () => { _interpIsPlaying = false; freezeRenderedPosition() },
  })

  // 播放速度
  const playbackSpeed = ref(normalizePlaybackSpeed(settings.playbackSpeed))
  const playbackPitch = ref(normalizePlaybackPitch(settings.playbackPitch))
  const vinylEffectEnabled = ref(settings.vinylEffectEnabled === true)
  let listenTogetherSyncRateMultiplier: number | null = null

  function effectivePlaybackSpeed(): number {
    return effectivePlaybackRate(playbackSpeed.value, listenTogetherSyncRateMultiplier)
  }

  function setListenTogetherSyncPlaybackRate(multiplier: number | null) {
    listenTogetherSyncRateMultiplier = multiplier === null
      ? null
      : Math.max(0.9, Math.min(1.1, multiplier))
    const nowMs = currentRenderedPosition()
    _interpSpeed = effectivePlaybackSpeed()
    _interpAnchorMs = nowMs
    _interpAnchorTime = performance.now()
    _interpRenderedMs = nowMs
    interpolatedPositionMs.value = nowMs
    if (_speedInvokeTimer) clearTimeout(_speedInvokeTimer)
    _speedInvokeTimer = setTimeout(() => {
      _speedInvokeTimer = null
      void applyPlaybackParameter('speed')
    }, 80)
  }

  async function setSpeed(spd: number) {
    const next = normalizePlaybackSpeed(spd)
    const wasPlaying = _interpIsPlaying
    // 先锚定当前渲染位置，立刻切换插值速度，歌词/进度同步跟手
    const nowMs = currentRenderedPosition()
    playbackSpeed.value = next
    settings.playbackSpeed = next
    _interpSpeed = effectivePlaybackSpeed()
    _interpAnchorMs = nowMs
    _interpAnchorTime = performance.now()
    _interpRenderedMs = nowMs
    interpolatedPositionMs.value = nowMs
    // 通知歌词组件强制 seek 到当前点，避免倍速后视觉落后
    if (wasPlaying) {
      lastSeekCommand.value = {
        seq: lastSeekCommand.value.seq + 1,
        positionMs: nowMs,
        source: 'local',
        requestGeneration: playbackRequestToken,
      }
    }
    // 去抖后再下发：滑条 @input 每 tick 都会触发，只需送出最后的值。
    // 后端在输出端保持音调地实时变速，UI/插值已即时更新，音频落地晚 200ms 无感
    if (_speedInvokeTimer) clearTimeout(_speedInvokeTimer)
    _speedInvokeTimer = setTimeout(() => {
      _speedInvokeTimer = null
      void applyPlaybackParameter('speed')
    }, 200)
  }

  async function setPitch(pitch: number) {
    playbackPitch.value = normalizePlaybackPitch(pitch)
    settings.playbackPitch = playbackPitch.value
    // 音调不参与媒体时钟和歌词插值，只改变 DSP 的重采样倍率
    if (_pitchInvokeTimer) clearTimeout(_pitchInvokeTimer)
    _pitchInvokeTimer = setTimeout(() => {
      _pitchInvokeTimer = null
      void applyPlaybackParameter('pitch')
    }, 80)
  }

  let vinylEffectRevision = 0
  let vinylEffectApplyChain: Promise<void> = Promise.resolve()
  function applyPlaybackParameter(parameter: 'speed' | 'pitch' | 'loudness'): Promise<void> {
    vinylEffectApplyChain = Promise.all([audioEffectsApplyChain, vinylEffectApplyChain]).then(async () => {
      if (parameter === 'speed') await invoke('set_speed', { speed: effectivePlaybackSpeed() })
      else if (parameter === 'pitch') await invoke('set_pitch', { pitch: playbackPitch.value })
      else await invoke('set_loudness_gain', { gainMb: loudnessGainMb.value })
    }).catch(error => log.warn(`playback ${parameter} not applied:`, error))
    return vinylEffectApplyChain
  }
  /** WASAPI 独占开关；name 为当前选中的输出设备，后端据此强制重建输出流 */
  function setAudioExclusiveMode(enabled: boolean, name: string | null) {
    return invoke('set_audio_exclusive_mode', { enabled, name })
  }
  async function setVinylEffect(enabled: boolean) {
    vinylEffectEnabled.value = enabled
    settings.vinylEffectEnabled = enabled
    // 切换时保留手动音调，并把尚未下发的滑条值一并应用
    if (_speedInvokeTimer) clearTimeout(_speedInvokeTimer)
    if (_pitchInvokeTimer) clearTimeout(_pitchInvokeTimer)
    _speedInvokeTimer = null
    _pitchInvokeTimer = null
    const revision = ++vinylEffectRevision
    vinylEffectApplyChain = Promise.all([audioEffectsApplyChain, vinylEffectApplyChain]).then(async () => {
      if (revision !== vinylEffectRevision) return
      await invoke('set_pitch', { pitch: playbackPitch.value })
      await invoke('set_speed', { speed: effectivePlaybackSpeed() })
      await invoke('set_vinyl_effect', { enabled })
    }).catch(error => log.warn('vinyl effect not applied:', error))
    await vinylEffectApplyChain
  }

  let audioEffectsRevision = 0
  let audioEffectsTimer: ReturnType<typeof setTimeout> | null = null
  let audioEffectsApplyChain: Promise<void> = Promise.resolve()

  function applyNativeAudioEffects(): Promise<void> {
    if (audioEffectsTimer) clearTimeout(audioEffectsTimer)
    audioEffectsTimer = null
    const revision = ++audioEffectsRevision
    const snapshot = normalizeAudioEffectsSettings(settings.audioEffects)
    // 请求串行，已排队的旧配置不能覆盖更新的滑条或重置结果
    audioEffectsApplyChain = audioEffectsApplyChain.then(async () => {
      if (revision !== audioEffectsRevision) return
      await invoke('set_audio_effects', { settings: snapshot, outputDevice: audioEffectsOutputDevice.value })
    }).catch(error => log.warn('native audio effects not applied:', error))
    return audioEffectsApplyChain
  }

  function scheduleNativeAudioEffects() {
    ++audioEffectsRevision
    if (audioEffectsTimer) clearTimeout(audioEffectsTimer)
    audioEffectsTimer = setTimeout(() => { void applyNativeAudioEffects() }, 48)
  }

  const {
    setVolume, adoptVolume, effectivePlaybackPitch,
    audioEffects, audioEffectsOutputDevice, audioEffectsProfile, listeningTuning,
    updateAudioEffects, updateAudioEffectsProfile, updateAudioEffectsSound, setAudioEffectsPreset,
    setListeningTuning, resetListeningTuning, resetAudioEffectsSection, saveAudioEffectsPreset,
    deleteAudioEffectsPreset, exportAudioEffectsPreset, importAudioEffectsPreset, importAutoEq, refreshAudioEffectsStats,
    loudnessGainMb, equalizerEnabled, equalizerPresetId, equalizerBands, hasActiveEffects,
    setLoudnessGain, setEqualizer, setEqualizerPreset, decoderCapabilities, loadDecoderCapabilities,
  } = createAudioEffects({
    settings, volume, playbackSpeed, playbackPitch, vinylEffectEnabled, savePlayerState,
    effectivePlaybackSpeed, applyPlaybackParameter, scheduleNativeAudioEffects, setSpeed, setPitch, setVinylEffect,
  })

  async function resetAudioEffects() {
    if (_speedInvokeTimer) clearTimeout(_speedInvokeTimer)
    if (_pitchInvokeTimer) clearTimeout(_pitchInvokeTimer)
    _speedInvokeTimer = null
    _pitchInvokeTimer = null
    if (audioEffectsTimer) clearTimeout(audioEffectsTimer)
    audioEffectsTimer = null
    ++audioEffectsRevision
    ++vinylEffectRevision
    settings.audioEffects = normalizeAudioEffectsSettings({ ...DEFAULT_AUDIO_EFFECTS_SETTINGS,
      userPresets: settings.audioEffects.userPresets })
    loudnessGainMb.value = 0
    equalizerEnabled.value = false
    equalizerPresetId.value = 'flat'
    equalizerBands.value = [0, 0, 0, 0, 0]
    playbackSpeed.value = 1.0
    playbackPitch.value = 1.0
    vinylEffectEnabled.value = false
    settings.loudnessGainMb = 0
    settings.equalizerEnabled = false
    settings.equalizerPresetId = 'flat'
    settings.equalizerBands = [0, 0, 0, 0, 0]
    settings.playbackSpeed = 1.0
    settings.playbackPitch = 1.0
    settings.vinylEffectEnabled = false
    const nowMs = currentRenderedPosition()
    _interpSpeed = effectivePlaybackSpeed()
    _interpAnchorMs = nowMs
    _interpAnchorTime = performance.now()
    _interpRenderedMs = nowMs
    interpolatedPositionMs.value = nowMs
    const resetRequest = Promise.all([audioEffectsApplyChain, vinylEffectApplyChain]).then(async () => {
      await invoke('reset_audio_effects')
      await invoke('set_speed', { speed: effectivePlaybackSpeed() })
    })
    audioEffectsApplyChain = resetRequest.catch(error => log.warn('native audio effects reset not applied:', error))
    const results = await Promise.allSettled([
      resetRequest,
    ])
    for (const result of results) {
      if (result.status === 'rejected') log.warn('audio effects reset not applied:', result.reason)
    }
  }

  async function applyPersistedSettings() {
    if (_speedInvokeTimer) clearTimeout(_speedInvokeTimer)
    if (_pitchInvokeTimer) clearTimeout(_pitchInvokeTimer)
    _speedInvokeTimer = null
    _pitchInvokeTimer = null
    volume.value = Math.max(0, Math.min(1, settings.volume))
    playbackSpeed.value = normalizePlaybackSpeed(settings.playbackSpeed)
    playbackPitch.value = normalizePlaybackPitch(settings.playbackPitch)
    vinylEffectEnabled.value = settings.vinylEffectEnabled === true
    loudnessGainMb.value = Math.round(Math.max(0, Math.min(1500, settings.loudnessGainMb)))
    equalizerEnabled.value = settings.equalizerEnabled
    equalizerPresetId.value = settings.equalizerPresetId
    equalizerBands.value = settings.equalizerBands.map(value => Math.round(Math.max(-1500, Math.min(1500, value))))
    _interpSpeed = effectivePlaybackSpeed()

    const restored: Array<[string, Promise<unknown>]> = [
      ['volume', invoke('set_volume', { level: volume.value })],
      // 先登记独占开关，随后的设备恢复（或这里的强制重建）才会按独占建流
      ['exclusive output', setAudioExclusiveMode(settings.audioExclusiveMode, settings.audioOutputDevice || null)],
      ['output device', invoke('set_audio_output_device', { name: settings.audioOutputDevice || null })
        .catch((error) => {
          log.warn('preferred output device unavailable, using the system default:', error)
          return invoke('set_audio_output_device', { name: null })
        })],
      ['speed', invoke('set_speed', { speed: effectivePlaybackSpeed() })],
      ['pitch', invoke('set_pitch', { pitch: playbackPitch.value })],
      ['vinyl effect', setVinylEffect(vinylEffectEnabled.value)],
      ['loudness gain', invoke('set_loudness_gain', { gainMb: loudnessGainMb.value })],
      ['volume normalization', invoke('set_normalize_volume', { enabled: settings.normalizeVolume })],
      ['multichannel dynamic range compression', invoke('set_multichannel_drc', { enabled: settings.multichannelDrc })],
      ['channel balance', invoke('set_volume_balance', { balance: settings.volumeBalance })],
      ['equalizer', invoke('set_equalizer', { enabled: equalizerEnabled.value, bandLevelsMb: equalizerBands.value })],
    ]
    const results = await Promise.allSettled(restored.map(([, request]) => request))
    results.forEach((result, index) => {
      if (result.status === 'rejected') log.warn(`persisted ${restored[index][0]} not applied:`, result.reason)
    })
    await refreshAudioEffectsStats().catch(error => log.warn('audio effects output unavailable:', error))
    await applyNativeAudioEffects()
  }

  /** 等正在改这个文件的操作做完；之后恢复播放可能要重新联网取流，不等 */
  async function audioFileOperationFinished(filePath?: string): Promise<void> {
    await audioFileMutations.get(audioFilePathKey(filePath))?.finished
  }

  async function withReleasedAudioFile<T>(filePath: string, operation: () => Promise<T>): Promise<T> {
    const key = audioFilePathKey(filePath)
    if (audioFileMutations.has(key)) throw new Error('An operation on this audio file is already in progress')
    const track = currentTrack.value
    // 局域网房间接管时引擎播的是房间下发的音频：只释放文件，不重置也不恢复本地播放，
    // 否则恢复会变成在房间里重新点这首，所有人从头播放
    const usesFile = !!track && !lanTakeover() && (
      (!isLoadingAudio.value && loadedPlaybackRequestToken === playbackRequestToken && audioFilePathKey(_currentLoadedFromDownloadPath) === key)
      || audioFilePathKey(track.audioUrl) === key
      || (isLoadingAudio.value && audioFilePathKey(downloadedTrackForPlayback(track)?.filePath) === key)
    )
    let finishMutation!: () => void
    const mutation = {
      trackId: usesFile ? track?.id || null : null,
      requestToken: null as number | null,
      shouldResume: usesFile && (isPlaying.value || isLoadingAudio.value),
      releasesCurrentPlayback: usesFile,
      positionMs: positionMs.value,
      finished: new Promise<void>(resolve => { finishMutation = resolve }),
    }
    audioFileMutations.set(key, mutation)
    let requestToken: number | null = null
    try {
      if (usesFile && track) {
        requestToken = ++playbackRequestToken
        mutation.requestToken = requestToken
        playbackStartupWatchdog.cancel()
        replacePlaybackDemand(null)
        _interpIsPlaying = false
        freezeRenderedPosition()
        mutation.positionMs = positionMs.value
        isPlaying.value = false
        isLoadingAudio.value = false
        _needsReload = true
        deferredPlaybackSeek = null
        pendingSeek = null
        seekGuardUntil = 0
        await invoke('begin_playback_request', {
          requestGeneration: requestToken, trackId: track.id,
          source: getPlaybackSourceKind(track) || track.source || 'local',
        })
      }
      await invoke<boolean>('release_audio_file', { path: filePath })
      if (requestToken !== null && requestToken === playbackRequestToken) {
        _currentLoadedFromDownloadPath = null
        isPlayingFromDownload.value = false
        isPlayingFromCache.value = false
        audioInfo.value = null
        loadedPlaybackRequestToken = 0
      }
      return await operation()
    } finally {
      audioFileMutations.delete(key)
      finishMutation()
      const resumeTrack = currentTrack.value
      if (requestToken !== null && requestToken === playbackRequestToken && resumeTrack && track && resumeTrack.id === track.id) {
        _needsReload = true
        savePlayerState()
        if (mutation.shouldResume && (isRemotePlaybackTrack(resumeTrack) || resumeTrack.audioUrl)) {
          try {
            await play(resumeTrack, 'local_safety', mutation.positionMs, true)
          } catch (error) {
            log.warn('Resume after audio file operation failed:', error)
          }
        } else {
          isPlaying.value = false
        }
      }
    }
  }

  function handleDownloadedFileRemoved(trackId: string, filePath?: string) {
    const key = audioFilePathKey(filePath)
    if (key) {
      queue.value = queue.value.map(track => audioFilePathKey(track.audioUrl) === key ? { ...track, audioUrl: '' } : track)
      if (currentTrack.value && audioFilePathKey(currentTrack.value.audioUrl) === key) {
        currentTrack.value = { ...currentTrack.value, audioUrl: '' }
      }
    }
    if (!currentTrack.value || currentTrack.value.id !== trackId) return
    if (filePath && _currentLoadedFromDownloadPath && _currentLoadedFromDownloadPath !== filePath) return

    _currentLoadedFromDownloadPath = null
    isPlayingFromDownload.value = false
    lastUrlResolveTime = 0
    if (!isPlaying.value) {
      _needsReload = true
    }
  }

  const { trayPlaybackState, needsPageForPlayback, restoreOnStartup } = createTrayHandoff({
    ...core, audioInfo, isPlayingFromDownload, isPlayingFromCache, currentStreamUrl, loadedPlaybackTrackKey,
    currentBiliVideoSkipTarget, startupPending: playbackStartupPending, audioFileMutations,
    biliSkipRules: () => useBiliVideoSkipStore().rules,
    request: {
      token: () => playbackRequestToken,
      loadedToken: () => loadedPlaybackRequestToken,
      needsReload: () => _needsReload,
      needsFreshUrl: () => _reloadNeedsFreshUrl,
      source: () => ({ downloadPath: _currentLoadedFromDownloadPath, resolvedAt: lastUrlResolveTime }),
      markNeedsReload: () => { _needsReload = true },
      markNeedsFreshUrl: () => { _reloadNeedsFreshUrl = true },
      adopt: (generation, source) => {
        playbackRequestToken = generation
        loadedPlaybackRequestToken = generation
        _needsReload = false
        _currentLoadedFromDownloadPath = source.downloadPath
        lastUrlResolveTime = source.resolvedAt
      },
      abandon: () => {
        void invoke('abandon_previous_playback', { requestGeneration: ++playbackRequestToken })
          .catch(error => log.warn('could not stop the previous page request:', error))
      },
    },
    localPlaylistSource: localPlaylistSourceAccess,
    currentRenderedPosition, selectedTrackPosition, setRenderedPosition, startInterpolationFromRenderedPosition,
    pendingReplayIndex,
    insertQueueNext, heartbeatSession, restoreHeartbeatState,
    setResolvedStreamUrls, prepareBiliVideoSkipTrack, readPlaybackAudioInfo, applyPersistedSettings,
    playbackRate: effectivePlaybackSpeed, maybePrefetchNext,
  })

  loadPlayerState()
  restoreHeartbeatState()
  restoreOnStartup()
  void loadDecoderCapabilities()

  return {
    isPlaying, currentTrack, currentBiliVideoSkipTarget, positionMs, durationMs, queue, queueEpoch, queueIndex,
    queueDisplayIndices, queueDisplayCurrentIndex,
    repeatMode, shuffleEnabled, volume, lyrics, playError, isLoadingAudio, isLoadingAudioSlow,
    hasPlaybackSession, loadedPlaybackTrackKey,
    heartbeatEnabled, heartbeatAvailable, heartbeatSearching, setHeartbeatEnabled, applyShuffleButtonMode,
    isHeartbeatInserted,
    audioLevel, beatImpulse, audioInfo, isPlayingFromDownload, isPlayingFromCache,
    lastCommandSource, lastCommandSequence, lastSeekCommand, isRemoteSyncGuardActive, nativeTrackEndCount, nativeTrackEndPositionMs,
    playbackSpeed, playbackPitch, vinylEffectEnabled, effectivePlaybackPitch, setVinylEffect, setAudioExclusiveMode,
    currentStreamUrl, sleepTimerMode, sleepTimerTotalMs, sleepRemainingSeconds,
    loudnessGainMb, equalizerEnabled, equalizerPresetId, equalizerBands, hasActiveEffects,
    audioEffects, audioEffectsProfile, audioEffectsOutputDevice, updateAudioEffects, updateAudioEffectsProfile,
    listeningTuning, setListeningTuning, resetListeningTuning,
    updateAudioEffectsSound, setAudioEffectsPreset, resetAudioEffectsSection, saveAudioEffectsPreset,
    deleteAudioEffectsPreset, exportAudioEffectsPreset, importAudioEffectsPreset, importAutoEq, refreshAudioEffectsStats,
    progress, interpolatedPositionMs, interpolatedProgress, addPositionView: _interpFrames.addView, livePositionMs, isPlaybackClockAdvancing, effectivePlaybackSpeed,
    currentTimeFormatted, durationFormatted,
    initEvents, play, togglePlayPause, pause, resume, seekTo, next, previous, adoptLanPlayback, stopLanAtTrackEnd,
    // 入房前交给后端对齐代际基线（见 lan_cmd）
    playbackGenerationFloor: () => playbackRequestToken,
    /** loadedPlaybackTrackKey 那首歌的播放代际 */
    loadedPlaybackGeneration: () => loadedPlaybackRequestToken,
    flushPlayerState, flushForTray, stateForReload, trayPlaybackState, needsPageForPlayback,
    toggleRepeatMode, toggleShuffle, cyclePlayMode, applyListenTogetherPlaybackMode,
    playMode, setVolume, setSpeed, setPitch, setListenTogetherSyncPlaybackRate, getCurrentStreamUrl, getCurrentStreamUrls,
    resolveShareableStreamUrls, playbackSourceSettings,
    localPlaylistIdFor,
    setLoudnessGain, setEqualizer, setEqualizerPreset, resetAudioEffects,
    applyPersistedSettings, decoderCapabilities,
    startSleepTimer, startSleepTimerEndOfTrack, startSleepTimerEndOfQueue, cancelSleepTimer,
    playAll, shufflePlay, playQueueItem, addToQueueNext, addTracksToQueueNext, addToQueueEnd, moveQueueItem, rearrangeQueue, removeFromQueue,
    clearQueue,
    prefetchPlaybackTracks, prefetchIntent, upcomingTrack: () => nextPrefetchTracks()[0] ?? null,
    dislikeRevision, isDisliked, dislikedKeys, queueSkips, remainingInQueue, settleDislikes,
    nextQueueTrack: () => queue.value[indexAhead()] ?? null,
    updateCurrentTrackInfo, saveCustomTrackInfo, patchCurrentTrackSyncPayload, restoreOriginalTrackInfo, hasOriginalTrackInfo, relabelTracks,
    handleDownloadedFileRemoved, withReleasedAudioFile, audioFileOperationFinished, replayWithQuality, downloadedTrackForPlayback,
  }
})
