import { ref, watch, type Ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { createLogger } from '@/utils/logger'
import { liveSound } from '@/modules/mods/look/liveSound'
import { reportRejectedPlaybackStream } from '@/modules/playback/playbackSource'
import type { TrackInfo } from '@/types/track'
import { lanTakeover } from './lanTakeover'
import type { PlaybackCommandSource, PlaybackControl, SeekControl } from './types'

const log = createLogger('player')
/** 确认期间不断有新的播放控制时最多重试的次数，超过就交给用户的操作 */
const OUTPUT_REMOVED_CONFIRM_ATTEMPTS = 3

export interface PlayerEventsContext {
  currentTrack: Ref<TrackInfo | null>
  /** 正在播放的在线直链；断流时远端拒绝了它，要交回解析端 */
  currentStreamUrl: Ref<string | null>
  isPlaying: Ref<boolean>
  audioLevel: Ref<number>
  beatImpulse: Ref<number>
  /** token 仍是最新的播放请求 */
  isCurrentRequest: (token: number) => boolean
  /** 后端当前装载的正是 token 这次请求 */
  isLoadedRequest: (token: number) => boolean
  /** 每次播放控制（播放、暂停、继续、seek 等）递增 */
  lastCommandSequence: () => number
  /** 后端会话已丢失：下次继续时重新装载当前曲目 */
  markNeedsReload: () => void
  /** 暂停中跳转后等着换地址重新装载：后端还停在跳转前的位置 */
  isAwaitingFreshUrl: () => boolean
  /** 有 seek 还在等后端位置收敛 */
  hasPendingSeek: () => boolean
  /** seek 刚发出，后端还可能报告旧位置 */
  isWithinSeekGuard: () => boolean
  /** 进度插值正在按播放推进 */
  isInterpolating: () => boolean
  _startInterpolationLoop: () => void
  shouldAcceptPositionAfterSeek: (nextPositionMs: number, nextDurationMs?: number) => boolean
  normalizePositionAfterPause: (nextPositionMs: number) => number | null
  commitBackendPosition: (nextPositionMs: number, nextDurationMs?: number, forceRendered?: boolean) => void
  maybeAutoSkipBiliVideoInterval: (currentPositionMs: number, currentDurationMs: number) => boolean
  maybePersistProgress: () => void
  recoverStalledPlayback: (stalledPositionMs: number) => void
  handleTrackEnded: () => Promise<void>
  resume: PlaybackControl
  pause: PlaybackControl
  togglePlayPause: PlaybackControl
  next: (force?: boolean, commandSource?: PlaybackCommandSource) => Promise<void>
  previous: PlaybackControl
  seekTo: SeekControl
  /** 音量在后端已经改好，只更新界面和设置 */
  adoptVolume: (volume: number) => void
}

/** 后端播放事件与系统媒体键的监听（首次播放时才注册），以及原生曲终通知的去重 */
export function createPlayerEvents(ctx: PlayerEventsContext) {
  const {
    currentTrack, currentStreamUrl, isPlaying, audioLevel, beatImpulse, isCurrentRequest, isLoadedRequest, lastCommandSequence, markNeedsReload, isAwaitingFreshUrl, hasPendingSeek,
    isWithinSeekGuard, isInterpolating, _startInterpolationLoop, shouldAcceptPositionAfterSeek,
    normalizePositionAfterPause, commitBackendPosition, maybeAutoSkipBiliVideoInterval, maybePersistProgress,
    recoverStalledPlayback, handleTrackEnded, resume, pause, togglePlayPause, next, previous, seekTo, adoptVolume,
  } = ctx

  // 是否已初始化事件监听
  let eventsInitialized = false
  let lastNativeEnd: { requestGeneration: number; transition: number } | null = null
  const nativeTrackEndCount = ref(0)
  /** 最近一次曲终时引擎停在哪里，先于计数更新 */
  const nativeTrackEndPositionMs = ref(0)

  function acceptNativeTrackEnd(requestGeneration: number, transition: number, position: number, duration: number) {
    if (!isCurrentRequest(requestGeneration)
      || !isLoadedRequest(requestGeneration) || !isPlaying.value) return
    if (lastNativeEnd?.requestGeneration === requestGeneration && transition <= lastNativeEnd.transition) return
    // 刚发出的 seek 可能与旧的曲终通知在途交错，等位置收敛后再接受自然结束
    if (hasPendingSeek() && (isWithinSeekGuard() || !shouldAcceptPositionAfterSeek(position, duration))) return
    lastNativeEnd = { requestGeneration, transition }
    nativeTrackEndPositionMs.value = position
    nativeTrackEndCount.value++
    void handleTrackEnded().catch(error => log.warn('track advancement failed:', error))
  }

  /**
   * 等待确认期间若又有播放控制就重新确认：继续会先到后端而返回 false，
   * seek 不改变暂停态、后端仍确认，从而不因 seek 漏掉同步
   */
  async function confirmOutputRemovedPause(requestGeneration: number) {
    for (let attempt = 0; attempt < OUTPUT_REMOVED_CONFIRM_ATTEMPTS; attempt++) {
      const sequence = lastCommandSequence()
      let stillPaused: boolean
      try {
        stillPaused = await invoke<boolean>('confirm_output_removed_pause', { requestGeneration })
      } catch (error) {
        // 确认不了时按安全优先处理：宁可暂停，也不要从外放出声
        log.warn('output removal confirmation failed:', error)
        stillPaused = true
      }
      if (!stillPaused) return false
      if (sequence === lastCommandSequence()) return true
    }
    return false
  }

  /** 启动提交前收到的拔出通知，等 isPlaying 置为 true 后再确认 */
  let pendingOutputRemoval: number | null = null

  async function syncOutputRemovedPause(requestGeneration: number) {
    if (!await confirmOutputRemovedPause(requestGeneration)) return
    if (!isCurrentRequest(requestGeneration) || !isPlaying.value) return
    void pause('local_safety')
  }

  function initEvents() {
    if (eventsInitialized) return
    eventsInitialized = true
    _startInterpolationLoop()

    // 监听后端播放位置更新
    listen<{
      positionMs: number
      durationMs: number
      requestGeneration: number
      endedTransition?: number | null
    }>('player:position', (e) => {
      if (!isCurrentRequest(e.payload.requestGeneration)) return
      if (e.payload.endedTransition != null) {
        acceptNativeTrackEnd(e.payload.requestGeneration, e.payload.endedTransition, e.payload.positionMs, e.payload.durationMs)
        return
      }
      // seek 后时间窗口内忽略旧位置事件
      if (isWithinSeekGuard() || isAwaitingFreshUrl()) return
      if (!shouldAcceptPositionAfterSeek(e.payload.positionMs, e.payload.durationMs)) return
      const normalizedPositionMs = normalizePositionAfterPause(e.payload.positionMs)
      if (normalizedPositionMs === null) return
      commitBackendPosition(normalizedPositionMs, e.payload.durationMs)
      if (maybeAutoSkipBiliVideoInterval(normalizedPositionMs, e.payload.durationMs)) return

      // 节流保存播放进度（每 15s）
      if (isInterpolating()) {
        maybePersistProgress()
      }
    })

    // 监听音频电平
    listen<{ level: number; beat: number }>('player:audio-level', (e) => {
      audioLevel.value = e.payload.level
      beatImpulse.value = e.payload.beat
    })

    // 原生输出会话的版本可能变化，而前端播放命令序号不变（设备重建等）。
    listen<{ generation: number | null }>('player:live-sound-generation', ({ payload }) => {
      liveSound.observeGeneration(payload.generation)
    })

    // 监听播放完成（对齐 Android handleTrackEnded）
    listen<{
      requestGeneration: number
      endedTransition: number
      positionMs: number
      durationMs: number
    }>('player:track-ended', ({ payload }) => {
      acceptNativeTrackEnd(payload.requestGeneration, payload.endedTransition, payload.positionMs, payload.durationMs)
    })

    // 系统媒体键事件（SMTC / MPRIS，来自 Rust 后端）
    // 曲中断流: 后端发 stalled 而非 track-ended, 从当前位置重试当前曲, 超限再跳（PB-02）
    listen<{ positionMs: number; requestGeneration: number; forbidden?: boolean }>('player:playback-stalled', (e) => {
      // 局域网房间的音源由房间重新准备，本机不自行重试或跳歌
      if (!isCurrentRequest(e.payload.requestGeneration) || lanTakeover()) return
      // 直链被远端拒绝（403）：重新解析前交回后端作废它的令牌，否则下一次解析还会拿到同一个被拒的令牌
      if (e.payload.forbidden && currentTrack.value) {
        reportRejectedPlaybackStream(currentTrack.value, currentStreamUrl.value)
      }
      recoverStalledPlayback(e.payload.positionMs)
    })

    // 正在用的输出设备被拔出（耳机、蓝牙断开）：后端已立即暂停，这里同步成暂停态。
    // 和睡眠定时一样属于安全操作，一起听里也要生效
    // 通知发出后用户可能已经继续播放（同一 tick 先发出的媒体键、等待期间的操作），
    // 先向后端确认仍停在拔出造成的暂停上，不覆盖用户的意图
    listen<{ requestGeneration: number }>('player:output-device-removed', (e) => {
      const { requestGeneration } = e.payload
      if (!isCurrentRequest(requestGeneration)) return
      // play() 要等加载与延迟 seek 完成才置 isPlaying；后端只通知一次，先暂存，提交后再确认
      if (!isPlaying.value) {
        pendingOutputRemoval = requestGeneration
        return
      }
      void syncOutputRemovedPause(requestGeneration)
    })
    watch(isPlaying, (playing) => {
      const requestGeneration = pendingOutputRemoval
      if (!playing || requestGeneration === null) return
      pendingOutputRemoval = null
      // resume() 先置 isPlaying 再同步发出继续命令；推迟到下一个任务再确认，
      // 让继续先到后端，用户主动继续时确认返回 false，不会被这条旧通知暂停
      setTimeout(() => {
        if (isCurrentRequest(requestGeneration)) void syncOutputRemovedPause(requestGeneration)
      }, 0)
    }, { flush: 'sync' })

    // 暂停态下输出会话重建失败被丢弃：下次继续时从当前位置重新装载，不自动开始播放
    listen<{ requestGeneration: number }>('player:output-session-lost', (e) => {
      if (isCurrentRequest(e.payload.requestGeneration)) markNeedsReload()
    })

    listen('media:play', () => {
      void resume()
    })

    listen('media:pause', () => {
      void pause()
    })

    listen('media:toggle', () => {
      if (currentTrack.value) void togglePlayPause()
    })

    listen('media:next', () => {
      next()
    })

    listen('media:previous', () => {
      previous()
    })

    listen<{ positionMs: number }>('media:seek-requested', (e) => {
      void seekTo(e.payload.positionMs)
    })

    listen<{ volume: number }>('media:volume-changed', (e) => {
      adoptVolume(e.payload.volume)
    })
  }

  return { initEvents, nativeTrackEndCount, nativeTrackEndPositionMs }
}
