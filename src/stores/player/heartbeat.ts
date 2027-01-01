import { computed, ref, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import i18n from '@/i18n'
import { useAuthStore } from '@/stores/auth'
import { recordDislikeOutcome } from '@/stores/heartbeat/dislikeOutcome'
import { useDislikesStore } from '@/stores/heartbeat/dislikes'
import { countExpirations, inSharedRoom, type PlaybackDislikes } from '@/stores/heartbeat/playbackDislikes'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { useToastStore } from '@/stores/toast'
import { neteaseArtistsOfSong, neteaseNameOnlyArtistsOfSong } from '@/modules/library/artistNavigation'
import { parseNeteaseSong } from '@/modules/library/neteaseHome'
import { countExhausted } from '@/modules/netease/dislikedArtists'
import { entryKey, filterDisliked, songDislikeKeys, type DislikeFilterResult } from '@/modules/netease/dislikeRules'
import {
  HEARTBEAT_BATCH_SIZE, HEARTBEAT_REFILL_THRESHOLD, HeartbeatFailureGate, type HeartbeatSession,
  heartbeatKey, heartbeatSongId, planHeartbeatInsertion, planHeartbeatRemoval, upcomingHeartbeatCount,
} from '@/modules/playback/heartbeat'
import { createLogger } from '@/utils/logger'
import { runPageWork } from '@/modules/persistence/pageWork'
import type { TrackInfo } from '@/types/track'
import type { PlayerCoreState } from './types'

const log = createLogger('heartbeat')

const STORAGE_KEY = 'neri:heartbeat-state'

interface HeartbeatBatchResponse {
  status: 'ok' | 'login_required' | 'empty' | 'failed'
  songs: unknown[]
}

type PersistedHeartbeatState = HeartbeatSession

interface HeartbeatBatch extends DislikeFilterResult<TrackInfo> {
  /** 有候选，只是全被名单拦下了：接口是正常的，不算取歌失败 */
  allBlocked: boolean
}

export function readPersistedHeartbeatState(raw: string | null): PersistedHeartbeatState | null {
  if (!raw) return null
  try {
    const parsed = JSON.parse(raw) as Partial<PersistedHeartbeatState> | null
    if (!parsed || typeof parsed.enabled !== 'boolean') return null
    const insertedKeys = Array.isArray(parsed.insertedKeys)
      ? parsed.insertedKeys.filter((key): key is string => typeof key === 'string' && !!key)
      : []
    return { enabled: parsed.enabled, insertedKeys }
  } catch {
    return null
  }
}

export interface HeartbeatContext extends Pick<PlayerCoreState,
  'settings' | 'queue' | 'queueIndex' | 'currentTrack' | 'isPlaying' | 'shuffleEnabled'>,
  Pick<PlaybackDislikes, 'dislikeRevision' | 'queueSkips'> {
  savePlayerState: () => void
  maybePrefetchNext: () => void
}

/**
 * 网易云心动模式（对齐 Android PlaybackHeartbeat）：开启时在当前歌后面补一批官方推荐，
 * 快播完再补；关闭时把插进去的歌删掉，队列回到开启前的样子
 */
export function createHeartbeat(ctx: HeartbeatContext) {
  const { settings, queue, queueIndex, currentTrack, isPlaying, savePlayerState, maybePrefetchNext, dislikeRevision, queueSkips } = ctx
  const t = i18n.global.t

  const heartbeatEnabled = ref(false)
  /** 开启后第一批推荐还没回来，按钮据此显示「正在寻找」 */
  const heartbeatSearching = ref(false)
  /** 心动插进队列的歌；随状态一起落盘，冷启动后关闭也能还原原队列 */
  const insertedKeys = ref(new Set<string>())
  const failureGate = new HeartbeatFailureGate()
  /** 每次开关变化 +1：上一轮会话在途的请求回来后整份丢弃，不会串到新会话里 */
  let sessionGeneration = 0
  /** 每次切歌 +1：请求期间 A→B→A 切回来，锚点歌曲虽然一样，结果也算过期 */
  let trackRevision = 0
  let marksRevision = 0
  let fillInFlight = false
  /** 「拿不到推荐」每个会话只说一次，熔断时不再重复 */
  let failureNoticeShown = false
  let recheckAfterFill = false

  const heartbeatAvailable = computed(() =>
    useAuthStore().netease.loggedIn && heartbeatSongId(currentTrack.value) !== null)

  function persistHeartbeatState() {
    try {
      if (!settings.keepPlaybackMode) {
        localStorage.removeItem(STORAGE_KEY)
        return
      }
      const state: PersistedHeartbeatState = { enabled: heartbeatEnabled.value, insertedKeys: [...insertedKeys.value] }
      localStorage.setItem(STORAGE_KEY, JSON.stringify(state))
    } catch (error) {
      log.warn('persist heartbeat state failed:', error)
    }
  }

  function setInsertedKeys(keys: Iterable<string>) {
    insertedKeys.value = new Set(keys)
  }

  /** 用户「下一首播放」的歌：补歌插入点要越过它们，播到或换队列后失效 */
  let pinnedNextKeys = new Set<string>()

  function shouldFill(): boolean {
    if (!heartbeatEnabled.value || failureGate.isOpen || inSharedRoom()) return false
    if (!heartbeatAvailable.value) return false
    if (queueIndex.value < 0 || queueIndex.value >= queue.value.length) return false
    const upcoming = upcomingHeartbeatCount(queue.value, queueIndex.value, insertedKeys.value, queueSkips())
    return upcoming <= HEARTBEAT_REFILL_THRESHOLD
  }

  function excludedSongIds(): number[] {
    // 按次数屏蔽的歌要取回来才能计次，只有永久屏蔽的不用再要
    const blocked = useDislikesStore().entries.filter(entry => entry.kind === 'SONG' && entry.permanent)
    const keys = [...queue.value.map(heartbeatKey), ...blocked.map(entry => entry.key)]
    const ids = keys.map(id => heartbeatSongId({ id })).filter((id): id is number => id !== null)
    return [...new Set(ids)]
  }

  function selectBatch(songs: readonly unknown[]): HeartbeatBatch {
    const candidates = songs.flatMap((raw) => {
      const track = parseNeteaseSong(raw)
      return track ? [{ item: track, keys: songDislikeKeys(track, neteaseArtistsOfSong(raw), neteaseNameOnlyArtistsOfSong(raw)) }] : []
    })
    const result = filterDisliked(candidates, useDislikesStore().rules, Date.now())
    return { ...result, allBlocked: candidates.length > 0 && result.accepted.length === 0 }
  }

  async function requestBatch(seedSongId: number): Promise<HeartbeatBatch> {
    try {
      const response = await invoke<HeartbeatBatchResponse>('get_netease_heartbeat_songs', {
        seedSongId, limit: HEARTBEAT_BATCH_SIZE, excludeIds: excludedSongIds(),
      })
      if (response.status !== 'ok') log.info('heartbeat batch unavailable:', response.status)
      return selectBatch(response.songs)
    } catch (error) {
      log.warn('heartbeat batch request failed:', error)
      return selectBatch([])
    }
  }

  /** 可以发起补歌时返回锚定的当前歌；正在补时只记下补完后再查一次 */
  function claimFillAnchor(): TrackInfo | null {
    if (!shouldFill()) return null
    if (fillInFlight) {
      recheckAfterFill = true
      return null
    }
    const anchor = currentTrack.value
    return heartbeatSongId(anchor) === null ? null : anchor
  }

  async function fetchFillBatch(anchor: TrackInfo, generation: number, showSearching: boolean) {
    fillInFlight = true
    heartbeatSearching.value = showSearching
    try {
      return await runPageWork(() => requestBatch(heartbeatSongId(anchor)!))
    } finally {
      fillInFlight = false
      if (generation === sessionGeneration) heartbeatSearching.value = false
    }
  }

  function isStaleFill(generation: number, revision: number): boolean {
    return generation !== sessionGeneration || revision !== trackRevision || !heartbeatEnabled.value
      // 退出登录后才回来的是上一个账号的推荐
      || !useAuthStore().netease.loggedIn
  }

  /** 首批就拿不到要立刻说明，否则用户点了心动却什么都没发生；之后连续失败到熔断再说，每个会话只说一次 */
  function noteEmptyFill(reason: string, allBlocked: boolean) {
    if (allBlocked) failureGate.recordSuccess()
    const tripped = !allBlocked && failureGate.recordFailure()
    if (failureNoticeShown || !(tripped || reason === 'enable')) return
    failureNoticeShown = true
    useToastStore().show(t('player.heartbeat_candidates_insufficient'))
  }

  /** 返回真正插进队列的歌 */
  function insertFillBatch(batch: TrackInfo[], reason: string): TrackInfo[] {
    const plan = planHeartbeatInsertion(queue.value, queueIndex.value, insertedKeys.value, batch, pinnedNextKeys)
    if (!plan) return []
    failureGate.recordSuccess()
    queue.value = plan.queue
    setInsertedKeys([...insertedKeys.value, ...plan.added.map(heartbeatKey)])
    log.info(`heartbeat inserted ${plan.added.length} (reason=${reason}, queue=${queue.value.length})`)
    savePlayerState()
    persistHeartbeatState()
    maybePrefetchNext()
    return plan.added
  }

  /**
   * 在当前歌后面补一批心动歌。期间开关被切过或用户切走了歌，结果整份丢弃，
   * 切走的情况按新的当前歌再检查一次。拿不到歌按原有顺序继续播，不打断播放
   */
  async function fillHeartbeatQueue(reason: string) {
    const anchor = claimFillAnchor()
    if (!anchor) return
    const generation = sessionGeneration
    const revision = trackRevision
    const marks = marksRevision
    const batch = await fetchFillBatch(anchor, generation, reason === 'enable')
    if (inSharedRoom()) return
    if (isStaleFill(generation, revision)) {
      log.debug(`heartbeat batch dropped (reason=${reason})`)
      void recheck()
      return
    }
    const added = insertFillBatch(batch.accepted, reason)
    void recordDislikeOutcome(batch, added)
    if (added.length === 0) noteEmptyFill(reason, batch.allBlocked)
    // 没拿到歌时只有期间改过标记才再查，否则会一直重试
    if (added.length > 0 || marks !== marksRevision) void recheck()
  }

  async function recheck() {
    if (!recheckAfterFill) return
    recheckAfterFill = false
    await fillHeartbeatQueue('recheck')
  }

  function removeHeartbeatSongs(restoreQueue: boolean) {
    const keys = insertedKeys.value
    setInsertedKeys([])
    if (!restoreQueue || keys.size === 0 || queue.value.length === 0) return
    const plan = planHeartbeatRemoval(queue.value, queueIndex.value, keys)
    if (plan.removed === 0) return
    queue.value = plan.queue
    queueIndex.value = plan.currentIndex
    log.info(`heartbeat off, restored queue (removed=${plan.removed})`)
    savePlayerState()
    maybePrefetchNext()
  }

  /** 一起听房间里只拦开启，关闭永远放行，否则进房间后就再也关不掉了；界面不可用时不提供心动档，这里只是兜底 */
  function canEnableHeartbeat(): boolean {
    if (inSharedRoom()) {
      useToastStore().show(t('player.heartbeat_room_cannot_enable'))
      return false
    }
    return heartbeatAvailable.value
  }

  function startHeartbeatSession(enabled: boolean) {
    sessionGeneration++
    recheckAfterFill = false
    heartbeatSearching.value = false
    failureGate.reset()
    failureNoticeShown = false
    heartbeatEnabled.value = enabled
    log.info('heartbeat ->', enabled)
  }

  /** 开启或关闭心动模式；返回是否真的切到了目标状态 */
  function setHeartbeatEnabled(enabled: boolean, options: { restoreQueue?: boolean } = {}): boolean {
    if (enabled && !canEnableHeartbeat()) return false
    if (heartbeatEnabled.value === enabled) return true
    startHeartbeatSession(enabled)
    if (enabled) {
      setInsertedKeys([])
      void fillHeartbeatQueue('enable')
    } else {
      removeHeartbeatSongs(options.restoreQueue ?? true)
    }
    persistHeartbeatState()
    return true
  }

  /** 随机与心动互斥：开随机前先关心动，删掉插进来的歌后随机池才是原队列 */
  function turnOffHeartbeatBeforeShuffle() {
    if (heartbeatEnabled.value) setHeartbeatEnabled(false)
  }

  /**
   * 用户自己把这首歌加进队列后，它不再算心动插入的，关心动时不能删。
   * 「下一首播放」还要记下来，之后补进来的推荐排在它后面
   */
  function releaseHeartbeatOwnership(tracks: readonly TrackInfo[], options: { playNext?: boolean } = {}) {
    const keys = new Set(tracks.map(heartbeatKey))
    if (options.playNext) pinnedNextKeys = new Set([...pinnedNextKeys, ...keys])
    const kept = [...insertedKeys.value].filter(key => !keys.has(key))
    if (kept.length === insertedKeys.value.size) return
    setInsertedKeys(kept)
    persistHeartbeatState()
  }

  /** 用户从队列删掉的歌之后再被别处加回来，就是用户自己的歌了，关心动时不能删 */
  function forgetHeartbeatTrack(track: TrackInfo) {
    pinnedNextKeys.delete(heartbeatKey(track))
    releaseHeartbeatOwnership([track])
  }

  /** 整体替换队列（换歌单播放、清空）后，队列里的歌都不归心动模式所有 */
  function clearHeartbeatInsertedSongs() {
    pinnedNextKeys = new Set()
    if (insertedKeys.value.size === 0) return
    setInsertedKeys([])
    persistHeartbeatState()
  }

  /** 轻量模式释放页面时交给原生端暂存，与「记住播放模式」无关 */
  function heartbeatSession(): HeartbeatSession {
    return {
      enabled: heartbeatEnabled.value,
      insertedKeys: [...insertedKeys.value],
      pinnedNextKeys: [...pinnedNextKeys],
    }
  }

  /**
   * 冷启动只恢复开关和插入记录，不补歌：开始播放或切歌时再检查。
   * session：从托盘重建页面、撤销清空队列都不是冷启动，心动会话照旧接回，不看「记住播放模式」
   */
  function restoreHeartbeatState(session: HeartbeatSession | null = null) {
    const state = session
      ?? (settings.keepPlaybackMode ? readPersistedHeartbeatState(localStorage.getItem(STORAGE_KEY)) : null)
    if (!state) return
    const queued = new Set(queue.value.map(heartbeatKey))
    const stillQueued = (keys: string[] = []) => new Set(keys.filter(key => queued.has(key)))
    setInsertedKeys(stillQueued(state.insertedKeys))
    pinnedNextKeys = stillQueued(state.pinnedNextKeys)
    heartbeatEnabled.value = state.enabled
    if (session) persistHeartbeatState()
  }

  function isHeartbeatInserted(track: TrackInfo): boolean {
    return insertedKeys.value.has(heartbeatKey(track))
  }

  watch(() => currentTrack.value?.id, (id) => {
    trackRevision++
    if (!id) return
    // 播到的「下一首」已经兑现，不再挡在推荐前面
    pinnedNextKeys.delete(id)
    void fillHeartbeatQueue('songChanged')
  })
  // 后面的推荐被标成不喜欢后不会再播，剩下的可能不够了；取消标记后，之前全被拦下的推荐又能用了。
  // 补歌自己也会记一次跳过，拦的还是那几个、或者只是次数刚用完，都不再补，否则会接着把别的次数也用掉。
  // 推荐总是按整份名单筛，不看「播放时也跳过」的开关
  const expirations = countExpirations(() => useDislikesStore().rules)
  const markedKeys = () => [expirations.value, useDislikesStore().rules.blockedKeys(Date.now())] as const
  // 打开「播放时也跳过」以后，队列里剩下能播的可能不够了
  const isSkipping = () => settings.dislikeListInPlaybackEnabled
  watch([dislikeRevision, markedKeys, isSkipping], ([, , skips], [, [, before], skipped]) => {
    const now = markedKeys()[1], used = new Set(useDislikesStore().entries.filter(countExhausted).map(entryKey))
    const changed = skips !== skipped || [...now].some(key => !before.has(key)) || [...before].some(key => !now.has(key) && !used.has(key))
    if (!changed) return
    marksRevision++
    if (isPlaying.value) void fillHeartbeatQueue('dislikesChanged')
  })
  // 关着「记住播放模式」时不落盘；中途打开要立刻补存一份，否则重启后插进来的推荐就删不掉了
  watch(() => settings.keepPlaybackMode, persistHeartbeatState)
  watch(isPlaying, (playing) => {
    if (playing) void fillHeartbeatQueue('resume')
  })
  // 启动和托盘重建时登录状态晚于播放恢复，之前因为「未登录」跳过的补歌在这里补上
  watch(() => useAuthStore().netease.loggedIn, (loggedIn) => {
    if (loggedIn && isPlaying.value) void fillHeartbeatQueue('loggedIn')
  })
  // 一起听房间里的播放由房间控制，心动选出来的歌没人会听；进房间直接关，队列交给房间同步
  watch(() => useListenTogetherStore().roomId, (roomId) => {
    if (!roomId || !heartbeatEnabled.value) return
    setHeartbeatEnabled(false, { restoreQueue: false })
    useToastStore().show(t('player.heartbeat_room_auto_disabled'))
  })

  return {
    heartbeatEnabled, heartbeatAvailable, heartbeatSearching,
    setHeartbeatEnabled, turnOffHeartbeatBeforeShuffle, releaseHeartbeatOwnership, forgetHeartbeatTrack,
    clearHeartbeatInsertedSongs, restoreHeartbeatState, heartbeatSession, isHeartbeatInserted, fillHeartbeatQueue,
  }
}
