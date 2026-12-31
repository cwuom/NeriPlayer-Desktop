import { toRaw } from 'vue'
import { originalOf, originalsOf } from '@/modules/mods/app/labels'
import { useHistoryStore } from '@/stores/history'
import { useSettingsStore } from '@/stores/settings'
import {
  LONG_FORM_MIN_DURATION_MS,
  longFormPositionForPersistence,
  resolveLongFormResumePosition,
} from '@/modules/playback/longFormProgress'
import {
  buildPersistedPlaybackQueue,
  restorePersistedPlaybackQueue,
  type PersistedPlaybackQueue,
} from '@/modules/playback/playerState'
import {
  finishLegacyPlayerStateCleanup,
  LEGACY_PLAYER_STATE_KEY,
  persistUserData,
  preloadedUserData,
} from '@/modules/persistence/userData'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { createLogger } from '@/utils/logger'
import type { RepeatMode, TrackInfo } from '@/types/track'
import { lanTakeover } from './lanTakeover'
import type { PlayerCoreState } from './types'

const uiLog = createLogger('playback-ui')

// 状态持久化：正常运行写用户数据库，浏览器开发模式退回 localStorage
const PLAYER_STATE_KEY = LEGACY_PLAYER_STATE_KEY
let _persistDebounceTimer: ReturnType<typeof setTimeout> | null = null
// 数据库里确定存着的队列（序列化结果）；队列不变时只更新播放状态行。
// 有队列正在写、或写失败时为 null：那时不知道库里会是哪一份，不能省略队列
let _lastPersistedQueueJson: string | null = null
let _queueWriteSequence = 0
let _progressPersistTime = 0
const PERSIST_DEBOUNCE_MS = 250
const PROGRESS_PERSIST_INTERVAL_MS = 15000

type PersistedPlayerState = PersistedPlaybackQueue<TrackInfo> & {
  volume: number
  positionMs?: number
  repeatMode?: RepeatMode
  shuffleEnabled?: boolean
}

export interface PlayerPersistenceContext extends PlayerCoreState {
  currentRenderedPosition: () => number
  selectedTrackPosition: () => number
  setRenderedPosition: (position: number, durationOverride?: number) => number
  rebuildShuffleBag: () => void
  /** 恢复出的播放上下文还没装进后端，首次播放需要重新加载 */
  markNeedsReload: (needsReload: boolean) => void
}

/** 播放状态持久化与恢复，以及长音频的续播进度 */
export function createPlayerPersistence(ctx: PlayerPersistenceContext) {
  const {
    queue, queueIndex, currentTrack, volume, repeatMode, shuffleEnabled, durationMs, positionMs,
    hasPlaybackSession, queueSelectionNeedsPlayback, currentRenderedPosition, selectedTrackPosition, setRenderedPosition, rebuildShuffleBag, markNeedsReload,
  } = ctx

  // 状态持久化函数
  function persistedPlayerState(compact = false): PersistedPlayerState {
    const settings = useSettingsStore()
    const session = lanTakeover()?.persistedSession() ?? {
      tracks: queue.value, index: queueIndex.value, current: currentTrack.value,
      positionMs: selectedTrackPosition(), repeat: repeatMode.value, shuffle: shuffleEnabled.value,
    }
    const persistedQueue = buildPersistedPlaybackQueue(
      // 队列是深层响应式的，序列化时逐字段经过代理，几千首歌会让界面停顿
      originalsOf(toRaw(session.tracks).map(track => toRaw(track))),
      session.index,
      session.current && originalOf(session.current),
      compact,
    )
    const state: PersistedPlayerState = {
      ...persistedQueue,
      volume: volume.value,
    }
    if (settings.keepProgress) {
      state.positionMs = session.positionMs
    }
    if (settings.keepPlaybackMode) {
      state.repeatMode = session.repeat
      state.shuffleEnabled = session.shuffle
    }
    return state
  }

  /** 队列已确认入库时 state.queue 为 null，沿用数据库里的那份 */
  function unsavedPlayerState() {
    const state = persistedPlayerState()
    const queueJson = JSON.stringify(state.queue)
    const queueUnchanged = queueJson === _lastPersistedQueueJson
    return { state: queueUnchanged ? { ...state, queue: null } : state, queueJson, queueUnchanged }
  }

  async function persistPlayerStateToDatabase() {
    const { state, queueJson, queueUnchanged } = unsavedPlayerState()
    if (!queueUnchanged) {
      _queueWriteSequence++
      _lastPersistedQueueJson = null
    }
    const queueWrite = _queueWriteSequence
    try {
      await persistUserData('save_playback_state', { state })
      // 写入按顺序落库，之后又写了别的队列时以最后那次为准
      if (queueWrite === _queueWriteSequence) _lastPersistedQueueJson = queueJson
      finishLegacyPlayerStateCleanup()
      uiLog.info('state persisted', {
        queueSize: queue.value.length,
        queueIndex: queueIndex.value,
        trackId: currentTrack.value?.id,
        queueWritten: !queueUnchanged,
      })
      return { ...state, queue: null }
    } catch (error) {
      uiLog.error('state persistence failed:', error)
      return null
    }
  }

  /**
   * 队列已入库，托盘直接退出时只需更新同一行的进度。
   * 页面释放后不再定期写长音频的续播位置，释放前先写一次。
   */
  async function flushForTray() {
    if (!preloadedUserData()) return null
    cancelScheduledPersist()
    persistCurrentLongFormProgress()
    return persistPlayerStateToDatabase()
  }

  function cancelScheduledPersist() {
    if (_persistDebounceTimer) clearTimeout(_persistDebounceTimer)
    _persistDebounceTimer = null
  }

  /** 退出前立即落盘，避免防抖定时器尚未执行 */
  async function flushPlayerState(): Promise<void> {
    if (_persistDebounceTimer) {
      clearTimeout(_persistDebounceTimer)
      _persistDebounceTimer = null
    }
    if (preloadedUserData()) {
      await persistPlayerStateToDatabase()
      return
    }
    try {
      localStorage.setItem(PLAYER_STATE_KEY, JSON.stringify(persistedPlayerState()))
      uiLog.info('state persisted', {
        queueSize: queue.value.length,
        queueIndex: queueIndex.value,
        trackId: currentTrack.value?.id,
        positionMs: currentRenderedPosition(),
      })
    } catch (fullStateError) {
      try {
        const compactState = persistedPlayerState(true)
        localStorage.setItem(PLAYER_STATE_KEY, JSON.stringify(compactState))
        uiLog.warn('full queue persistence failed, compact state saved:', {
          queueSize: queue.value.length,
          trackId: currentTrack.value?.id,
          error: fullStateError,
        })
      } catch (compactStateError) {
        uiLog.error('state persistence failed:', {
          fullStateError,
          compactStateError,
        })
      }
    }
  }

  /** 页面重新加载前的播放状态：离开时的写入可能还排在队里没发出，由新页面直接接手 */
  function stateForReload(): Record<string, unknown> {
    return { ...unsavedPlayerState().state }
  }

  /** 保存播放器状态（250ms debounce） */
  function savePlayerState() {
    if (_persistDebounceTimer) clearTimeout(_persistDebounceTimer)
    _persistDebounceTimer = setTimeout(() => {
      void flushPlayerState()
    }, PERSIST_DEBOUNCE_MS)
  }

  /** 启动前预取的数据库快照；没有后端时读取 localStorage */
  function readPersistedPlayerState(): Record<string, unknown> | null {
    const preloaded = preloadedUserData()
    if (preloaded) return preloaded.playbackState
    const raw = localStorage.getItem(PLAYER_STATE_KEY)
    return raw ? JSON.parse(raw) : null
  }

  /** 恢复播放器状态（store 初始化时调用，不自动播放） */
  function loadPlayerState() {
    try {
      hasPlaybackSession.value = false
      const state = readPersistedPlayerState()
      if (!state) return
      const settings = useSettingsStore()

      const restored = restorePersistedPlaybackQueue(
        state.queue,
        state.queueIndex,
        state.hasPlaybackSession,
        state.currentTrackId,
        state.currentTrackPlaylistKey,
        normalizeTrack,
        track => !!track.id && (!!track.audioUrl || !track.id.startsWith('local:')),
      )
      queue.value = restored.queue
      queueIndex.value = restored.queueIndex
      currentTrack.value = restored.currentTrack
      markNeedsReload(restored.hasPlaybackSession)
      // 恢复的是可见播放上下文；音频后端会在用户再次点击播放时装载
      hasPlaybackSession.value = restored.hasPlaybackSession

      if (settings.keepProgress && typeof state.positionMs === 'number') {
        setRenderedPosition(state.positionMs)
      }

      if (settings.keepPlaybackMode) {
        if (typeof state.repeatMode === 'string' && ['off', 'all', 'one'].includes(state.repeatMode)) {
          repeatMode.value = state.repeatMode as RepeatMode
        }
        if (typeof state.shuffleEnabled === 'boolean') {
          shuffleEnabled.value = state.shuffleEnabled
          if (state.shuffleEnabled && queue.value.length > 1) {
            rebuildShuffleBag()
          }
        }
      }

      // 恢复 durationMs 以便 UI 显示进度条
      if (currentTrack.value && currentTrack.value.durationMs > 0) {
        durationMs.value = currentTrack.value.durationMs
      }
      uiLog.info('state restored', {
        queueSize: queue.value.length,
        queueIndex: queueIndex.value,
        trackId: currentTrack.value?.id,
        positionMs: positionMs.value,
        miniPlayerVisible: hasPlaybackSession.value,
      })
    } catch (error) {
      uiLog.warn('state restore failed:', error)
    }
  }

  /** 节流保存进度（每 15s，对齐 Android scheduleStatePersist） */
  function maybePersistProgress() {
    const now = Date.now()
    if (now - _progressPersistTime >= PROGRESS_PERSIST_INTERVAL_MS) {
      _progressPersistTime = now
      savePlayerState()
      persistCurrentLongFormProgress()
    }
  }

  /** 长音频进度写进播放历史，随同步在其它设备续播（对齐 Android PlaybackProgressOwner） */
  function persistLongFormProgress(track: TrackInfo | null, trackPositionMs: number) {
    if (!track || queueSelectionNeedsPlayback.value) return
    const settings = useSettingsStore()
    const trackDurationMs = Math.max(track.durationMs || 0, currentTrack.value === track ? durationMs.value : 0)
    const remembered = longFormPositionForPersistence(settings.rememberLongFormProgress, trackDurationMs, trackPositionMs)
    if (remembered !== null) useHistoryStore().updateResumePosition(track, remembered)
  }

  function persistCurrentLongFormProgress() {
    persistLongFormProgress(currentTrack.value, currentRenderedPosition())
  }

  function rememberedLongFormStart(track: TrackInfo): number {
    const settings = useSettingsStore()
    if (!settings.rememberLongFormProgress || track.durationMs < LONG_FORM_MIN_DURATION_MS) return 0
    return resolveLongFormResumePosition(true, track.durationMs, 0, useHistoryStore().rememberedPosition(track))
  }

  return {
    flushPlayerState, flushForTray, stateForReload, savePlayerState, loadPlayerState, maybePersistProgress,
    persistLongFormProgress, persistCurrentLongFormProgress, rememberedLongFormStart,
  }
}
