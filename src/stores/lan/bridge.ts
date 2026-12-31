/**
 * 房间状态 -> 播放器显示，播放器操作 -> 房间请求。
 * 进房前记住本机播放上下文，离房后作为暂停态交还（对齐 Android LanGuestPlaybackSnapshot）
 */
import { convertFileSrc } from '@tauri-apps/api/core'
import { watch, type Ref, type WatchStopHandle } from 'vue'
import i18n from '@/i18n'
import { usePlayerStore } from '@/stores/player'
import { setLanTakeover, type LanPersistedSession, type LanTakeoverHandlers, type QueueBatchResult } from '@/stores/player/lanTakeover'
import { useToastStore } from '@/stores/toast'
import type { TrackInfo } from '@/types/track'
import type { ListenTogetherTrack } from '@/stores/listenTogether/protocol'
import { fromLanTrack, isPrivateChannel, fromWireModes, REPEAT_TO_WIRE, toLanQueue, toLanTrack } from './tracks'
import { planInsertion, type InsertPlacement } from './queueBatch'
import type { LanPresentation, LanQueueEdit, LanQueueState, LanUiState } from './types'

interface BridgeContext {
  state: Ref<LanUiState>
  presentation: Ref<LanPresentation | null>
  hostTracks: Map<string, TrackInfo>
  request: (intent: string, track: unknown, positionSeconds: number) => void
  /** 没有权限、没发出去时返回 false */
  editQueue: (edit: LanQueueEdit) => boolean
  /** 逐条按先后发出；没有权限或没发出去时返回 false */
  editQueueInOrder: (edits: LanQueueEdit[], sameRoom: () => boolean) => Promise<boolean>
  suspend: () => void
}

// 当前曲目单独记下：清空队列后仍在播放的那首不在队列里
type LocalSession = LanPersistedSession

/** 已经发给房间、还没等到结果的整队替换 */
interface PendingReplacement {
  baseRevision: number
  trackKeys: string[]
}

interface Addition {
  track: TrackInfo
  stillWanted: () => boolean
}

const sortedKeys = (tracks: readonly ListenTogetherTrack[]) => tracks.map(track => track.stableKey).sort()

export function createLanPlayerBridge(ctx: BridgeContext) {
  let stopWatch: WatchStopHandle | null = null
  let localSession: LocalSession | null = null
  let pendingReplacement: PendingReplacement | null = null

  const roomQueue = () => ctx.state.value.room?.queue
  const entries = () => roomQueue()?.entries ?? []
  const currentIndex = () => entries().findIndex(entry => entry.id === roomQueue()?.currentId)
  const playingTrack = () => ctx.state.value.room?.playback?.track
  const currentLanTrack = () => playingTrack() ?? entries()[currentIndex()]?.track ?? null

  /** 成员显示主控共享的名称和封面（主控自己的条目本来就完整） */
  function sharedPresentation(track: ListenTogetherTrack): LanPresentation | null {
    const shared = ctx.presentation.value
    return !ctx.state.value.hosting && shared?.trackKey === track.stableKey ? shared : null
  }

  function displayTrack(track: ListenTogetherTrack): TrackInfo {
    const base = fromLanTrack(track, ctx.hostTracks.get(track.stableKey))
    const shared = sharedPresentation(track)
    if (!shared) return base
    return {
      ...base,
      title: shared.name || base.title,
      artist: shared.artist || base.artist,
      album: shared.album || base.album,
      coverUrl: shared.coverPath ? convertFileSrc(shared.coverPath) : base.coverUrl,
    }
  }

  function queueView(): { tracks: TrackInfo[], index: number } {
    const index = currentIndex()
    const playing = playingTrack()
    // 还没收到队列快照时先显示房间正在放的那首
    if (index < 0 && playing) return { tracks: [displayTrack(playing)], index: 0 }
    return { tracks: entries().map(entry => displayTrack(entry.track)), index }
  }

  /**
   * 房间换上了本机要求的那份队列时返回 true。主控只接受基于最新版本的整队替换，换上之后正好是下一个版本，
   * 所以队列版本第一次往前走时就有结论：内容对得上是换上了，对不上是被拒绝了。随机播放会重排，不比较顺序
   */
  function settleReplacement(): boolean {
    const pending = pendingReplacement
    if (!pending || (roomQueue()?.revision ?? 0) <= pending.baseRevision) return false
    pendingReplacement = null
    const keys = sortedKeys(entries().map(entry => entry.track))
    return keys.length === pending.trackKeys.length && keys.every((key, index) => key === pending.trackKeys[index])
  }

  function apply() {
    const lan = ctx.state.value
    usePlayerStore().adoptLanPlayback({
      ...queueView(),
      ...fromWireModes(roomQueue()),
      replaced: settleReplacement(),
      playing: lan.outputPlaying,
      generation: lan.engineGeneration,
      positionMs: Math.round((lan.room?.playback?.positionSeconds ?? 0) * 1000),
    })
  }

  function positionSeconds() {
    return usePlayerStore().livePositionMs() / 1000
  }

  const entryFor = (track: ListenTogetherTrack) => entries().find(entry => entry.track.stableKey === track.stableKey)

  /** 本地文件只能由主控加入：成员的文件对其他设备不可达；已在房间里的条目可以直接选中 */
  function reachable(track: ListenTogetherTrack): boolean {
    return ctx.state.value.hosting || !isPrivateChannel(track.channelId) || !!entryFor(track)
  }

  function fail(code: string): null {
    useToastStore().error(i18n.global.t(`lan.errors.${code}`))
    return null
  }

  // 映射本地曲目要逐首算摘要：期间换了播放选择或离开了房间，旧结果不能再提交
  let choice = 0
  let session = 0
  const claimChoice = () => ++choice

  function still(expectedChoice: number, expectedSession: number) {
    return expectedChoice === choice && expectedSession === session
  }

  async function lanTrackFor(track: TrackInfo, valid: () => boolean): Promise<ListenTogetherTrack | null> {
    const lanTrack = await toLanTrack(track)
    if (!valid()) return null
    if (!lanTrack) return fail('UNSUPPORTED_TRACK')
    if (!reachable(lanTrack)) return fail('PRIVATE_SOURCE')
    if (ctx.state.value.hosting) ctx.hostTracks.set(lanTrack.stableKey, track)
    return lanTrack
  }

  async function addOne({ track, stillWanted }: Addition, placement: InsertPlacement, current: number) {
    const lanTrack = await lanTrackFor(track, () => current === session && stillWanted())
    if (lanTrack) ctx.editQueue({ type: 'INSERT', placement, tracks: [lanTrack] })
  }

  /** 播放状态和队列快照分开送到。还没收到快照时先当作队列里只有房间正在放的那首，加歌时才不会挪动它 */
  function queueToExtend(): LanQueueState {
    const playing = playingTrack()
    const entries = playing ? [{ id: playing.stableKey, track: playing }] : []
    return roomQueue() ?? { acceptsBatch: ctx.state.value.hosting, entries, currentId: playing?.stableKey }
  }

  /** `additions` 的先后就是想要的播放顺序；没有权限、没发出去或者离开了房间时返回 null */
  async function insertAll(additions: Addition[], placement: InsertPlacement, current: number): Promise<QueueBatchResult | null> {
    const mapped = await Promise.all(additions.map(async addition => ({ ...addition, lanTrack: await toLanTrack(addition.track) })))
    if (current !== session) return null
    const wanted = mapped.filter(({ stillWanted }) => stillWanted())
    const sources = new Map<string, TrackInfo>()
    const shareable = wanted.flatMap(({ track, lanTrack }) => {
      if (!lanTrack || !reachable(lanTrack)) return []
      sources.set(lanTrack.stableKey, track)
      return [lanTrack]
    })
    const room = queueToExtend()
    const playing = room.entries?.find(entry => entry.id === room.currentId)?.track.stableKey
    const { edits, taken } = planInsertion(room, shareable, placement)
    // 房间收下后马上可能要放，得先记住文件在哪
    if (ctx.state.value.hosting) {
      for (const { stableKey } of edits.flatMap(edit => edit.tracks ?? [])) ctx.hostTracks.set(stableKey, sources.get(stableKey)!)
    }
    if (edits.length && !await ctx.editQueueInOrder(edits, () => current === session)) return null
    return {
      added: [...sources.keys()].filter(key => key !== playing && taken.has(key)).length,
      refused: wanted.length - shareable.filter(track => taken.has(track.stableKey)).length,
    }
  }

  async function addMany(additions: Addition[], placement: InsertPlacement, current: number) {
    const result = await insertAll(additions, placement, current)
    if (result?.refused) useToastStore().error(i18n.global.t('lan.songs_refused', { count: result.refused }))
  }

  let gathering: { placement: InsertPlacement, additions: Addition[] } | null = null

  /** 多选、电台和模组都是一首一首地加。同一刻加的收成一批，逐首发出去会超过主控每秒收的消息数，连接会被断开 */
  function gather(addition: Addition, placement: InsertPlacement) {
    if (gathering?.placement === placement) { gathering.additions.push(addition); return }
    const batch = gathering = { placement, additions: [addition] }
    const current = session
    queueMicrotask(() => {
      if (gathering === batch) gathering = null
      const { additions } = batch
      if (additions.length === 1) void addOne(additions[0], placement, current)
      // 排在下一首的歌，后加的离正在播放的更近
      else void addMany(placement === 'next' ? additions.reverse() : additions, placement, current)
    })
  }

  const handlers: LanTakeoverHandlers = {
    toggle() { ctx.request('TOGGLE', currentLanTrack(), positionSeconds()) },
    pause() { if (ctx.state.value.outputPlaying || ctx.state.value.pendingPlayback) ctx.request('PAUSE', currentLanTrack(), positionSeconds()) },
    // 主控的本机输出决定房间何时播完，主控的安全暂停就是暂停房间；成员只挂起本机
    suspend() {
      if (ctx.state.value.hosting) ctx.request('PAUSE', currentLanTrack(), positionSeconds())
      else ctx.suspend()
    },
    resume() { if (!ctx.state.value.outputPlaying) ctx.request('PLAY_PAUSE', currentLanTrack(), positionSeconds()) },
    seek(positionMs) { ctx.request('SEEK', currentLanTrack(), Math.max(0, positionMs) / 1000) },
    next() { claimChoice(); ctx.editQueue({ type: 'STEP', placement: 'next' }) },
    previous() { claimChoice(); ctx.editQueue({ type: 'STEP', placement: 'previous' }) },
    playTrack(track) {
      const token = [claimChoice(), session] as const
      void (async () => {
        const lanTrack = await lanTrackFor(track, () => still(...token))
        if (!lanTrack) return
        const existing = entryFor(lanTrack)
        if (existing) ctx.editQueue({ type: 'SELECT', targetId: existing.id })
        else ctx.editQueue({ type: 'REPLACE_CURRENT', tracks: [lanTrack] })
      })()
    },
    playQueue(tracks, index) {
      const token = [claimChoice(), session] as const
      void (async () => {
        const mapped = await toLanQueue(tracks, index, track => ctx.state.value.hosting || !isPrivateChannel(track.channelId))
        if (!still(...token)) return
        if (mapped.tracks.length === 0) { fail('UNSUPPORTED_TRACK'); return }
        if (ctx.state.value.hosting) mapped.sources.forEach((item, key) => ctx.hostTracks.set(key, item))
        const baseRevision = roomQueue()?.revision ?? 0
        const sent = ctx.editQueue({ type: 'REPLACE', tracks: mapped.tracks, currentIndex: Math.max(0, mapped.currentIndex) })
        pendingReplacement = sent ? { baseRevision, trackKeys: sortedKeys(mapped.tracks) } : null
      })()
    },
    playQueueItem(index) {
      claimChoice()
      const entry = entries()[index]
      if (entry) ctx.editQueue({ type: 'SELECT', targetId: entry.id })
    },
    addNext(track) { gather({ track, stillWanted: () => true }, 'next') },
    addAllNext(tracks) { return insertAll(tracks.map(track => ({ track, stillWanted: () => true })), 'next', session) },
    addEnd(track, stillWanted = () => true) { gather({ track, stillWanted }, 'end') },
    move(fromIndex, toIndex) {
      const list = entries()
      const target = list[fromIndex]
      const anchor = list[toIndex]
      if (!target || !anchor || fromIndex === toIndex) return
      // 拖动先在本机生效，房间确认后由快照校正（对齐 Android 的乐观移动）
      const player = usePlayerStore()
      const reordered = [...player.queue]
      const [moved] = reordered.splice(fromIndex, 1)
      reordered.splice(toIndex, 0, moved)
      player.queue = reordered
      ctx.editQueue({ type: 'MOVE', targetId: target.id, anchorId: anchor.id, placement: toIndex > fromIndex ? 'after' : 'before' })
    },
    remove(index) {
      const entry = entries()[index]
      if (entry) ctx.editQueue({ type: 'REMOVE', ids: [entry.id] })
    },
    clear() {
      const ids = entries().map(entry => entry.id)
      if (ids.length) ctx.editQueue({ type: 'REMOVE', ids })
    },
    setMode(repeat, shuffle) {
      ctx.editQueue({ type: 'MODE', repeatMode: REPEAT_TO_WIRE[repeat], shuffleEnabled: shuffle })
    },
    persistedSession() {
      return guestSession()
    },
  }

  function rememberLocalSession() {
    const player = usePlayerStore()
    localSession = {
      tracks: [...player.queue],
      index: player.queueIndex,
      current: player.currentTrack,
      positionMs: player.livePositionMs(),
      repeat: player.repeatMode,
      shuffle: player.shuffleEnabled,
    }
  }

  function attach() {
    // 房间队列由房间同步，心动补的歌不会被房间播放；与在线一起听一样进房即关
    const player = usePlayerStore()
    if (player.heartbeatEnabled) {
      player.setHeartbeatEnabled(false, { restoreQueue: false })
      useToastStore().show(i18n.global.t('player.heartbeat_room_auto_disabled'))
    }
    setLanTakeover(handlers)
    stopWatch?.()
    stopWatch = watch(
      () => [ctx.state.value.room, ctx.state.value.engineGeneration, ctx.state.value.outputPlaying, ctx.presentation.value],
      apply,
      { immediate: true },
    )
  }

  /** 主控的房间队列来自本机，离房后保留；成员恢复进房前自己的播放上下文 */
  function guestSession(): LocalSession | null {
    const wasHost = ctx.state.value.hosting || ctx.hostTracks.size > 0
    return wasHost ? null : localSession
  }

  function handBack(): LocalSession {
    const saved = guestSession()
    if (saved) return saved
    const player = usePlayerStore()
    return {
      tracks: player.queue.filter(track => track.source !== 'lan'),
      index: Math.max(0, player.queueIndex),
      current: player.currentTrack?.source === 'lan' ? null : player.currentTrack,
      positionMs: player.livePositionMs(),
      repeat: player.repeatMode,
      shuffle: false,
    }
  }

  function detach() {
    session++
    pendingReplacement = null
    stopWatch?.()
    stopWatch = null
    setLanTakeover(null)
    const restore = handBack()
    usePlayerStore().adoptLanPlayback({
      tracks: restore.tracks,
      index: restore.index,
      current: restore.current,
      playing: false,
      repeat: restore.repeat,
      shuffle: restore.shuffle,
      // 会话期间后端推进过代际，接过来后本机下一次播放才不会被判为过期请求
      generation: ctx.state.value.engineGeneration,
      positionMs: restore.positionMs,
      detached: true,
    })
    localSession = null
    // 房间里引擎固定 1× 而后端离房只还原进房前的速度；房间期间改过的偏好要重新下发，否则音频和进度插值速度不一致
    const player = usePlayerStore()
    void player.setSpeed(player.playbackSpeed)
  }

  function resolveKnownTrack(track: ListenTogetherTrack): TrackInfo | null {
    return isPrivateChannel(track.channelId) ? null : fromLanTrack(track)
  }

  return { attach, detach, rememberLocalSession, resolveKnownTrack }
}
