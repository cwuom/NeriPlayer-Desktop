import { toRaw } from 'vue'
import i18n from '@/i18n'
import { useToastStore } from '@/stores/toast'
import { isSameSong } from '@/modules/playback/playbackQueue'
import { getPlaybackSourceKind, isRemotePlaybackTrack } from '@/modules/playback/playbackSource'
import {
  shouldThrottlePlaybackRefresh,
  type PlaybackFailure,
  type PlaybackFailureDetails,
} from '@/modules/playback/playbackFailure'
import { playbackFailureText } from '@/modules/playback/mods/failureText'
import { failureAction as failureButton } from '@/stores/mods/app/gates'
import {
  resolvePlaybackFailureAdvanceAction, shouldRestartOnPrevious, type PlaybackStartupWatchdog,
} from '@/modules/playback/playbackPolicy'
import { isServerTrack } from '@/modules/server/serverSong'
import { createLogger } from '@/utils/logger'
import type { TrackInfo } from '@/types/track'
import type { PlaybackCommandSource, PlaybackControl, PlayerCoreState, PlayFunction, SeekControl } from './types'

const log = createLogger('player')

const translate = (key: string, params: unknown[] | Record<string, unknown> = {}): string =>
  Array.isArray(params) ? i18n.global.t(key, params) : i18n.global.t(key, params)

// 连续失败熔断
let consecutivePlayFailures = 0
const MAX_CONSECUTIVE_FAILURES = 10
// 需要登录的曲目直接跳过、不计入失败（对齐 Android）；整个队列都需要登录时停下
let consecutiveLoginSkips = 0
let _isAutoSkipping = false
let _stallRecovering = false
let _lastStallRecovery: { key: string; at: number } | null = null

// “下一首播放”选中当前曲目、且未开 shuffle 时，不能移动队列游标；记下待重播的 id，
// 让下一次 next() 消费。只在本次会话有效，不持久化。
let pendingReplayTrackId: string | null = null

// 启动看门狗：起播后迟迟不出声时原地重试，超过次数按失败跳过
let startupRecoveryAttempts = 0
let startupRecoveryTrackId: string | null = null
// 在线流装载成功也可能一直不出声：记下起播位置，后端进度真正越过它才算播起来。null 表示不必再等
let awaitingProgressFromMs: number | null = null
const PLAYBACK_PROGRESS_CONFIRM_MS = 1_000
const MAX_STARTUP_RECOVERY_ATTEMPTS = 2
const STARTUP_WATCHDOG_REMOTE_MS = 8_000
const STARTUP_WATCHDOG_YOUTUBE_MS = 12_000

export interface QueueNavigationContext extends PlayerCoreState {
  play: PlayFunction
  pause: PlaybackControl
  seekTo: SeekControl
  markCommandSource: (source: PlaybackCommandSource) => void
  blockedByListenTogether: (commandSource: PlaybackCommandSource) => boolean
  internalFollowUpSource: (commandSource: PlaybackCommandSource) => PlaybackCommandSource
  rebuildShuffleBag: () => void
  shiftShuffleIndicesForPlayNext: (insertIdx: number) => void
  shiftShuffleIndicesForRemove: (removeIdx: number) => void
  savePlayerState: () => void
  currentRenderedPosition: () => number
  /** 后端会话已不可用：停在指定位置，用户继续时重新取地址 */
  renewStreamOnResume: (track: TrackInfo, targetMs: number) => void
  /** token 仍是最新的播放请求 */
  isCurrentRequest: (token: number) => boolean
  playbackStartupWatchdog: PlaybackStartupWatchdog
}

/**
 * 队列推进：上一首/下一首、「下一首播放」的待重播、随机播放开关，
 * 以及共享连续失败计数的自动跳过（取流失败、启动卡住、曲中断流）
 */
export function createQueueNavigation(ctx: QueueNavigationContext) {
  const {
    settings, queue, queueIndex, currentTrack, positionMs, isPlaying, isLoadingAudio, queueSelectionNeedsPlayback,
    nextQueueOffset, repeatMode, shuffleEnabled, shuffleBag, shuffleHistory, shuffleFuture,
    play, pause, seekTo, markCommandSource, blockedByListenTogether, internalFollowUpSource,
    rebuildShuffleBag, shiftShuffleIndicesForPlayNext, shiftShuffleIndicesForRemove, savePlayerState,
    currentRenderedPosition, renewStreamOnResume, isCurrentRequest, playbackStartupWatchdog,
  } = ctx

  function schedulePlaybackStartupWatchdog(
    token: number,
    track: TrackInfo,
    startPositionMs: number,
    commandSource: PlaybackCommandSource,
  ): void {
    if (!isRemotePlaybackTrack(track)) return
    awaitingProgressFromMs = startPositionMs
    // 换了歌或用户重新点播，重试次数从头算；看门狗自己的重试不会以 local 发起
    if (commandSource === 'local' || startupRecoveryTrackId !== track.id) {
      startupRecoveryTrackId = track.id
      startupRecoveryAttempts = 0
    }
    const sourceKind = getPlaybackSourceKind(track)
    const timeoutMs = sourceKind === 'youtube'
      ? STARTUP_WATCHDOG_YOUTUBE_MS
      : STARTUP_WATCHDOG_REMOTE_MS
    playbackStartupWatchdog.schedule({
      timeoutMs,
      startPositionMs,
      getPositionMs: () => positionMs.value,
      isActive: () => isCurrentRequest(token)
        && currentTrack.value?.id === track.id
        && isPlaying.value
        && !isLoadingAudio.value,
      onStall: () => {
        if (!isCurrentRequest(token)) return
        const recoverySource = internalFollowUpSource(commandSource)
        if (startupRecoveryAttempts >= MAX_STARTUP_RECOVERY_ATTEMPTS) {
          playbackStartupWatchdog.cancel()
          skipUnplayableTrack(recoverySource, currentRenderedPosition())
          return
        }
        startupRecoveryAttempts += 1
        const resumePositionMs = currentRenderedPosition()
        void play(track, recoverySource, resumePositionMs, true)
      },
    })
  }

  /** 装载成功后清零失败计数；在线流的连续失败等进度走动再清，否则播不出声的歌会无限重试、整队列空转 */
  function resetPlaybackFailures(track: TrackInfo) {
    consecutiveLoginSkips = 0
    awaitingProgressFromMs = null
    if (!isRemotePlaybackTrack(track)) consecutivePlayFailures = 0
  }

  /** 收到当前播放的后端位置：越过起播位置才说明真的播起来了 */
  function confirmPlaybackProgress(backendPositionMs: number) {
    if (awaitingProgressFromMs === null
      || backendPositionMs - awaitingProgressFromMs <= PLAYBACK_PROGRESS_CONFIRM_MS) return
    awaitingProgressFromMs = null
    consecutivePlayFailures = 0
    startupRecoveryAttempts = 0
  }

  /** 重试也播不出来：计一次失败换下一首，连续失败过多或队列已空时停下 */
  function skipUnplayableTrack(commandSource: PlaybackCommandSource, stoppedAtMs: number) {
    const track = currentTrack.value
    if (track && isServerTrack(track)) {
      useToastStore().error(i18n.global.t('server.error_network'))
      void holdServerTrack(track, stoppedAtMs, commandSource)
      return
    }
    consecutivePlayFailures++
    useToastStore().error(i18n.global.t('player.playback_network_error'))
    if (consecutivePlayFailures >= MAX_CONSECUTIVE_FAILURES) {
      void pause(commandSource)
      useToastStore().error(i18n.global.t('player.too_many_failures'))
    } else if (queue.value.length === 0) {
      void pause(commandSource)
    } else if (!_isAutoSkipping) {
      _isAutoSkipping = true
      void next(true, commandSource).finally(() => { _isAutoSkipping = false })
    }
  }

  /**
   * 自建服务器断开时整个队列多半都播不了：停在原处等用户重试，不逐首跳过
   * （对齐 Android ServerPlaybackRecovery）
   */
  async function holdServerTrack(track: TrackInfo, stoppedAtMs: number, commandSource: PlaybackCommandSource) {
    // pause 会立即停下界面进度，记下重试位置要紧跟其后：等后端应答期间用户可能已经点了继续
    const paused = pause(commandSource)
    renewStreamOnResume(track, stoppedAtMs)
    await paused
  }

  /** 取流或解码失败：提示原因，再按熔断规则决定是否自动跳到下一首 */
  async function handlePlaybackFailure(
    failureReason: PlaybackFailure['reason'] | null,
    message: string,
    commandSource: PlaybackCommandSource,
    { action, decision, quiet }: PlaybackFailureDetails = {},
  ) {
    const toast = useToastStore()
    if (!quiet) toast.error(playbackFailureText(failureReason, message, translate), failureButton(action))

    const track = currentTrack.value
    if (track && isServerTrack(track) && !decision) {
      await holdServerTrack(track, positionMs.value, internalFollowUpSource(commandSource))
      return
    }

    const givenUp = countFailure(failureReason)
    const failureAction = givenUp || decision === 'stop' ? 'stop' : afterFailure()
    if (failureAction === 'stop') {
      if (consecutivePlayFailures >= MAX_CONSECUTIVE_FAILURES) {
        toast.error(i18n.global.t('player.too_many_failures', '连续播放失败过多，已停止'))
      }
      // 停在这首时上一首的后端会话只是静音、仍算播放中，不暂停的话系统媒体控件会一直显示播放
      await pause(internalFollowUpSource(commandSource))
      return
    }
    _isAutoSkipping = true
    try {
      await next(failureAction === 'wrap', internalFollowUpSource(commandSource))
    } finally {
      _isAutoSkipping = false
    }
  }

  /** 连续失败熔断；需要登录的曲目只跳过不计失败，但整队列都跳过一轮后停下 */
  function countFailure(reason: PlaybackFailure['reason'] | null): boolean {
    if (reason === 'requires_login' || reason === 'mod_sign_in') {
      return ++consecutiveLoginSkips >= Math.max(1, queue.value.length)
    }
    return ++consecutivePlayFailures >= MAX_CONSECUTIVE_FAILURES
  }

  /** 放不了的这首之后往哪走 */
  function afterFailure() {
    return resolvePlaybackFailureAdvanceAction({
      currentIndex: queueIndex.value,
      queueSize: queue.value.length,
      repeatAll: repeatMode.value === 'all',
      shuffle: shuffleEnabled.value,
      shuffleFutureSize: shuffleFuture.value.length,
      shuffleBagSize: shuffleBag.value.length,
    })
  }

  /** 曲中断流：后端发 stalled 而非 track-ended，从断流位置重试当前曲，超限再跳（PB-02） */
  function recoverStalledPlayback(stalledPositionMs: number) {
    const track = currentTrack.value
    if (!track || _stallRecovering) return
    // 同一首在冷却期内再次断流：不再原地重试（否则每次重启都会清零失败计数而无限循环），
    // 按失败处理并跳到下一首（对齐 Android URL_REFRESH_COOLDOWN_MS）
    const now = Date.now()
    if (shouldThrottlePlaybackRefresh(_lastStallRecovery, track.id, now)) {
      _lastStallRecovery = null
      skipUnplayableTrack('local_safety', stalledPositionMs)
      return
    }
    _lastStallRecovery = { key: track.id, at: now }
    _stallRecovering = true
    const resumeAt = Math.max(0, Math.round(stalledPositionMs))
    void play(track, 'local_safety', resumeAt, true)
      .catch(() => {
        if (!_isAutoSkipping) {
          _isAutoSkipping = true
          void next(true, 'local_safety').finally(() => { _isAutoSkipping = false })
        }
      })
      .finally(() => { _stallRecovering = false })
  }

  /** 播放的不是待重播那首时，作废「下一首播放」记下的当前曲目重播 */
  function discardSupersededReplay(trackId: string) {
    if (pendingReplayTrackId && trackId !== pendingReplayTrackId) pendingReplayTrackId = null
  }

  /**
   * 用户手动下一首（对齐 Android nextImpl）
   * - 不管 repeat_one，始终推进
   * - force=true 时列表末尾回绕
   * - Shuffle 模式使用三栈模型
   */
  async function next(force: boolean = false, commandSource: PlaybackCommandSource = 'local') {
    if (blockedByListenTogether(commandSource)) return
    markCommandSource(commandSource)
    log.info('next:', { source: commandSource, force, shuffle: shuffleEnabled.value, repeat: repeatMode.value, index: queueIndex.value, queueLen: queue.value.length })
    if (queue.value.length === 0) return
    // 用户手动操作重置失败计数（自动 skip 不重置）
    if (!_isAutoSkipping) {
      consecutivePlayFailures = 0
      consecutiveLoginSkips = 0
    }

    if (!shuffleEnabled.value && pendingReplayTrackId) {
      const replayIndex = pendingReplayIndex()
      pendingReplayTrackId = null
      if (replayIndex >= 0) {
        await play(queue.value[replayIndex], commandSource, 0, false, false)
        return
      }
    }

    let nextIdx: number
    if (shuffleEnabled.value) {
      // Shuffle 三栈模型
      if (shuffleFuture.value.length > 0) {
        // 优先从 future 栈弹出（previous 回退过的）
        if (!queueSelectionNeedsPlayback.value && queueIndex.value >= 0) shuffleHistory.value.push(queueIndex.value)
        nextIdx = shuffleFuture.value.pop()!
      } else if (shuffleBag.value.length > 0) {
        // 未播放池在重建时已洗牌，按顺序消费才能与队列和预取一致
        if (!queueSelectionNeedsPlayback.value && queueIndex.value >= 0) shuffleHistory.value.push(queueIndex.value)
        nextIdx = shuffleBag.value.shift()!
      } else {
        // bag 已空
        if (force || repeatMode.value === 'all') {
          rebuildShuffleBag()
          if (shuffleBag.value.length > 0) {
            if (!queueSelectionNeedsPlayback.value && queueIndex.value >= 0) shuffleHistory.value.push(queueIndex.value)
            nextIdx = shuffleBag.value.shift()!
          } else {
            // 队列只有当前这首：和顺序播放回绕到开头一样重播它
            nextIdx = queueIndex.value
          }
        } else {
          return // 顺序播放结束
        }
      }
    } else {
      const followingIdx = queueIndex.value + nextQueueOffset.value
      if (followingIdx < queue.value.length) {
        nextIdx = followingIdx
      } else {
        if (force || repeatMode.value === 'all') {
          nextIdx = 0
        } else {
          // 已在末尾，不动
          return
        }
      }
    }
    await play(queue.value[nextIdx], commandSource, 0, false, false, nextIdx, true)
  }

  /**
   * 用户手动上一首（对齐 Android previousImpl）
   * - 播放超过 3 秒则回到开头（可在设置里关闭，关闭后总是切到上一首）
   * - Shuffle 模式使用 history 栈回溯
   * - 非 shuffle：只有 repeat_all 才回绕到末尾
   */
  async function previous(commandSource: PlaybackCommandSource = 'local') {
    if (blockedByListenTogether(commandSource)) return
    markCommandSource(commandSource)
    log.info('previous:', { source: commandSource, shuffle: shuffleEnabled.value, positionMs: Math.round(positionMs.value) })
    consecutivePlayFailures = 0
    consecutiveLoginSkips = 0
    if (queue.value.length === 0) return

    // 媒体键、托盘、全局快捷键、桌面歌词都汇到这里，偏好只需在此判断一次
    if (shouldRestartOnPrevious(positionMs.value, settings.prevRestartsTrack)) {
      seekTo(0, commandSource)
      return
    }

    if (shuffleEnabled.value) {
      // Shuffle：从 history 栈回溯
      if (shuffleHistory.value.length > 0) {
        if (!queueSelectionNeedsPlayback.value && queueIndex.value >= 0) shuffleFuture.value.push(queueIndex.value)
        const prevIdx = shuffleHistory.value.pop()!
        await play(queue.value[prevIdx], commandSource, 0, false, false, prevIdx, true)
      } else {
        seekTo(0, commandSource) // 无历史，重新开始当前曲目
      }
      return
    }

    // 非 shuffle 模式
    if (queueIndex.value > 0) {
      await play(queue.value[queueIndex.value - 1], commandSource, 0, false, false, queueIndex.value - 1)
    } else if (repeatMode.value === 'all') {
      await play(queue.value[queue.value.length - 1], commandSource, 0, false, false, queue.value.length - 1)
    }
    // else: 已在开头且非列表循环，不动
  }

  async function toggleShuffle() {
    pendingReplayTrackId = null
    // 同 PB-03: 本地翻转, 不采信后端 toggle_shuffle 返回值
    shuffleEnabled.value = !shuffleEnabled.value
    // Shuffle 三栈管理
    if (shuffleEnabled.value) {
      rebuildShuffleBag()
      shuffleHistory.value = []
      shuffleFuture.value = []
    } else {
      shuffleBag.value = []
      shuffleHistory.value = []
      shuffleFuture.value = []
    }
    log.info('shuffle ->', shuffleEnabled.value)
    savePlayerState()
  }

  /** Index of the current-track replay queued by Play Next, or -1 if none/stale. */
  function pendingReplayIndex(): number {
    if (!pendingReplayTrackId) return -1
    return queue.value.findIndex(item => item.id === pendingReplayTrackId)
  }

  /**
   * 正在播放的歌刚被移除时，选中的就是还没播的下一首，新歌要插到它前面。
   * 随机播放的下一首由 shuffleFuture 决定，不受影响
   */
  function selectionIsWaiting(): boolean {
    return !shuffleEnabled.value && nextQueueOffset.value === 0
  }

  // Insert directly after the current track ("play next")
  function addToQueueNext(track: TrackInfo) {
    const existing = queue.value.findIndex(t => t.id === track.id)
    // The target is the current track: neither its slot nor the playback index may move,
    // it only has to become the next track. The remove-then-insert path below would drag
    // queueIndex onto the previous track and desynchronize the queue highlight.
    if (existing !== -1 && existing === queueIndex.value) {
      if (shuffleEnabled.value) shuffleFuture.value.push(existing)
      else pendingReplayTrackId = queue.value[existing]?.id ?? null
      savePlayerState()
      return
    }
    // A different Play Next request supersedes a queued current-track replay.
    pendingReplayTrackId = null
    if (existing !== -1) {
      if (shuffleEnabled.value) shiftShuffleIndicesForRemove(existing)
      queue.value.splice(existing, 1)
      if (existing < queueIndex.value) queueIndex.value--
    }
    // 插到待播的那首前面还要改为选中，否则先播的还是它
    const beforeSelection = selectionIsWaiting()
    const idx = beforeSelection ? queueIndex.value : queueIndex.value + 1
    queue.value.splice(idx, 0, track)
    if (beforeSelection) currentTrack.value = queue.value[idx]
    if (shuffleEnabled.value) shiftShuffleIndicesForPlayNext(idx)
    savePlayerState()
  }

  /** 一批歌插在哪：选中的那首后面，由这批歌接替它时在它前面，什么都没选中时在开头。`places` 是各首挪动以后的位置 */
  function batchPlace(places: number[], takesSelection: boolean): number {
    if (queueIndex.value < 0) return 0
    return places[queueIndex.value] + (takesSelection ? 0 : 1)
  }

  /** 队列里和它同一首的第一个位置 */
  function firstCopyFinder(): (track: TrackInfo) => number | undefined {
    const places = new Map<string, number[]>()
    const tracks = toRaw(queue.value)
    tracks.forEach((item, index) => {
      const same = places.get(item.id)
      if (same) same.push(index)
      else places.set(item.id, [index])
    })
    return track => places.get(track.id)?.find(index => isSameSong(tracks[index], track))
  }

  /**
   * 选中的一批歌按给定顺序接在正在播放的后面，已经在队列里的挪过来，正在播放的那首留在原处（对齐 Android insertAll）。
   * 队列最多放 `limit` 首，返回会接着播放的和放不下的各有几首
   */
  function addTracksToQueueNext(tracks: readonly TrackInfo[], limit = Infinity): { added: number, full: number } {
    const beforeSelection = selectionIsWaiting()
    // 正在播的那首被移除后，选中的只是替代它的歌，还没播，也可以挪
    const playing = queueSelectionNeedsPlayback.value ? undefined : queue.value[queueIndex.value]
    const firstCopy = firstCopyFinder()
    let room = limit - queue.value.length
    const wanted = tracks.filter(track => !playing || !isSameSong(playing, track))
    const added = wanted.filter(track => firstCopy(track) !== undefined || room-- > 0)
    const result = { added: added.length, full: wanted.length - added.length }
    if (added.length === 0) return result
    pendingReplayTrackId = null

    const moved = new Set(added.flatMap(track => firstCopy(track) ?? []))
    const kept: TrackInfo[] = []
    // 队列位置 -> 挪走重复的歌以后的位置
    const places = queue.value.map((item, index) => (moved.has(index) ? kept.length : kept.push(item) - 1))
    const takesSelection = beforeSelection || moved.has(queueIndex.value)
    const at = batchPlace(places, takesSelection)
    const shifted = (indices: number[]) => indices.filter(index => !moved.has(index))
      .map(index => (places[index] >= at ? places[index] + added.length : places[index]))

    queue.value = [...kept.slice(0, at), ...added, ...kept.slice(at)]
    if (takesSelection) {
      queueIndex.value = at
      currentTrack.value = queue.value[at]
      nextQueueOffset.value = 0
    } else if (queueIndex.value >= 0) {
      queueIndex.value = at - 1
    }
    if (shuffleEnabled.value) {
      shuffleBag.value = shifted(shuffleBag.value)
      shuffleHistory.value = shifted(shuffleHistory.value)
      // 待播栈后进先出，倒着放进去才按给定顺序播放
      shuffleFuture.value = [...shifted(shuffleFuture.value), ...added.map((_, index) => at + index).reverse()]
    }
    savePlayerState()
    return result
  }

  return {
    next, previous, toggleShuffle, pendingReplayIndex, addToQueueNext, addTracksToQueueNext, discardSupersededReplay,
    schedulePlaybackStartupWatchdog, resetPlaybackFailures, confirmPlaybackProgress, handlePlaybackFailure,
    recoverStalledPlayback,
  }
}
