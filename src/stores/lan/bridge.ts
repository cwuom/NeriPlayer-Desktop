/**
 * 房间状态 -> 播放器显示，播放器操作 -> 房间请求。
 * 进房前记住本机播放上下文，离房后作为暂停态交还（对齐 Android LanGuestPlaybackSnapshot）
 */
import { convertFileSrc } from '@tauri-apps/api/core'
import { watch, type Ref, type WatchStopHandle } from 'vue'
import i18n from '@/i18n'
import { usePlayerStore } from '@/stores/player'
import { setLanTakeover, type LanTakeoverHandlers } from '@/stores/player/lanTakeover'
import { useToastStore } from '@/stores/toast'
import type { RepeatMode, TrackInfo } from '@/types/track'
import type { ListenTogetherTrack } from '@/stores/listenTogether/protocol'
import { fromLanTrack, toLanTrack } from './tracks'
import type { LanPresentation, LanQueueEdit, LanUiState } from './types'

interface BridgeContext {
  state: Ref<LanUiState>
  presentation: Ref<LanPresentation | null>
  hostTracks: Map<string, TrackInfo>
  request: (intent: string, track: unknown, positionSeconds: number) => void
  editQueue: (edit: LanQueueEdit) => void
}

interface LocalSession {
  tracks: TrackInfo[]
  index: number
  positionMs: number
  repeat: RepeatMode
  shuffle: boolean
}

const REPEAT_FROM_WIRE: RepeatMode[] = ['off', 'one', 'all']
const REPEAT_TO_WIRE: Record<RepeatMode, number> = { off: 0, one: 1, all: 2 }

export function createLanPlayerBridge(ctx: BridgeContext) {
  let stopWatch: WatchStopHandle | null = null
  let localSession: LocalSession | null = null

  const entries = () => ctx.state.value.room?.queue?.entries ?? []
  const currentLanTrack = () => ctx.state.value.room?.playback?.track
    ?? entries().find(entry => entry.id === ctx.state.value.room?.queue?.currentId)?.track
    ?? null

  function displayTrack(track: ListenTogetherTrack): TrackInfo {
    const base = fromLanTrack(track, ctx.hostTracks.get(track.stableKey))
    const shared = ctx.presentation.value
    if (ctx.state.value.hosting || !shared || shared.trackKey !== track.stableKey) return base
    return {
      ...base,
      title: shared.name || base.title,
      artist: shared.artist || base.artist,
      album: shared.album || base.album,
      coverUrl: shared.coverPath ? convertFileSrc(shared.coverPath) : base.coverUrl,
    }
  }

  function apply() {
    const player = usePlayerStore()
    const lan = ctx.state.value
    const room = lan.room
    const queue = room?.queue
    const list = queue?.entries ?? []
    let tracks = list.map(entry => displayTrack(entry.track))
    let index = list.findIndex(entry => entry.id === queue?.currentId)
    const playingTrack = room?.playback?.track
    // 还没收到队列快照时先显示房间正在放的那首
    if (index < 0 && playingTrack) {
      tracks = [displayTrack(playingTrack)]
      index = 0
    }
    const playback = room?.playback
    player.adoptLanPlayback({
      tracks,
      index,
      playing: lan.outputPlaying,
      repeat: REPEAT_FROM_WIRE[queue?.repeatMode ?? 0] ?? 'off',
      shuffle: queue?.shuffleEnabled ?? false,
      generation: lan.engineGeneration,
      positionMs: playback ? Math.round((playback.positionSeconds ?? 0) * 1000) : 0,
    })
  }

  function positionSeconds() {
    return usePlayerStore().livePositionMs() / 1000
  }

  async function lanTrackFor(track: TrackInfo): Promise<ListenTogetherTrack | null> {
    const lanTrack = await toLanTrack(track)
    if (!lanTrack) {
      useToastStore().error(i18n.global.t('lan.errors.UNSUPPORTED_TRACK'))
      return null
    }
    if (!ctx.state.value.hosting && (lanTrack.channelId === 'local' || lanTrack.channelId === 'subsonic')
      && !entries().some(entry => entry.track.stableKey === lanTrack.stableKey)) {
      // 本地文件只能由主控加入：成员的文件对其他设备不可达
      useToastStore().error(i18n.global.t('lan.errors.PRIVATE_SOURCE'))
      return null
    }
    if (ctx.state.value.hosting) ctx.hostTracks.set(lanTrack.stableKey, track)
    return lanTrack
  }

  const handlers: LanTakeoverHandlers = {
    toggle() { ctx.request('TOGGLE', currentLanTrack(), positionSeconds()) },
    pause() { if (ctx.state.value.outputPlaying || ctx.state.value.pendingPlayback) ctx.request('PAUSE', currentLanTrack(), positionSeconds()) },
    resume() { if (!ctx.state.value.outputPlaying) ctx.request('PLAY_PAUSE', currentLanTrack(), positionSeconds()) },
    seek(positionMs) { ctx.request('SEEK', currentLanTrack(), Math.max(0, positionMs) / 1000) },
    next() { ctx.editQueue({ type: 'STEP', placement: 'next' }) },
    previous() { ctx.editQueue({ type: 'STEP', placement: 'previous' }) },
    playTrack(track) {
      void (async () => {
        const lanTrack = await lanTrackFor(track)
        if (!lanTrack) return
        const existing = entries().find(entry => entry.track.stableKey === lanTrack.stableKey)
        if (existing) ctx.editQueue({ type: 'SELECT', targetId: existing.id })
        else ctx.editQueue({ type: 'REPLACE_CURRENT', tracks: [lanTrack] })
      })()
    },
    playQueue(tracks, index) {
      void (async () => {
        const mapped: ListenTogetherTrack[] = []
        let currentIndex = -1
        for (const [position, item] of tracks.entries()) {
          const lanTrack = await toLanTrack(item)
          if (!lanTrack || (!ctx.state.value.hosting && lanTrack.channelId === 'local')) continue
          if (ctx.state.value.hosting) ctx.hostTracks.set(lanTrack.stableKey, item)
          if (position === index) currentIndex = mapped.length
          mapped.push(lanTrack)
        }
        if (mapped.length === 0) { useToastStore().error(i18n.global.t('lan.errors.UNSUPPORTED_TRACK')); return }
        ctx.editQueue({ type: 'REPLACE', tracks: mapped, currentIndex: Math.max(0, currentIndex) })
      })()
    },
    playQueueItem(index) {
      const entry = entries()[index]
      if (entry) ctx.editQueue({ type: 'SELECT', targetId: entry.id })
    },
    addNext(track) {
      void lanTrackFor(track).then(lanTrack => {
        if (lanTrack) ctx.editQueue({ type: 'INSERT', placement: 'next', tracks: [lanTrack] })
      })
    },
    addEnd(track) {
      void lanTrackFor(track).then(lanTrack => {
        if (lanTrack) ctx.editQueue({ type: 'INSERT', placement: 'end', tracks: [lanTrack] })
      })
    },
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
  }

  function rememberLocalSession() {
    const player = usePlayerStore()
    localSession = {
      tracks: [...player.queue],
      index: player.queueIndex,
      positionMs: player.livePositionMs(),
      repeat: player.repeatMode,
      shuffle: player.shuffleEnabled,
    }
  }

  function attach() {
    setLanTakeover(handlers)
    stopWatch?.()
    stopWatch = watch(
      () => [ctx.state.value.room, ctx.state.value.engineGeneration, ctx.state.value.outputPlaying, ctx.presentation.value],
      apply,
      { immediate: true },
    )
  }

  function detach() {
    stopWatch?.()
    stopWatch = null
    setLanTakeover(null)
    const player = usePlayerStore()
    const wasHost = ctx.state.value.hosting || ctx.hostTracks.size > 0
    // 主控的房间队列来自本机，离房后保留；成员恢复进房前自己的播放上下文
    const restore = !wasHost && localSession ? localSession : null
    player.adoptLanPlayback({
      tracks: restore?.tracks ?? [...player.queue].filter(track => track.source !== 'lan'),
      index: restore?.index ?? Math.max(0, player.queueIndex),
      playing: false,
      repeat: restore?.repeat ?? player.repeatMode,
      shuffle: false,
      generation: null,
      positionMs: restore?.positionMs ?? player.livePositionMs(),
      detached: true,
    })
    localSession = null
  }

  function resolveKnownTrack(track: ListenTogetherTrack): TrackInfo | null {
    if (track.channelId === 'local' || track.channelId === 'subsonic') return null
    return fromLanTrack(track)
  }

  return { attach, detach, rememberLocalSession, resolveKnownTrack }
}
