import type { Ref } from 'vue'
import type { RepeatMode, TrackInfo } from '@/types/track'
import { resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import { isQueueReplacement } from '@/modules/playback/playbackQueue'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import { lanTakeover, type LanTakeoverHandlers, type QueueBatchResult } from './lanTakeover'
import type { PlaybackCommandSource, PlayerCoreState } from './types'

/** 本地队列操作：局域网未接管时原样执行 */
export interface LocalQueueActions {
  next(force?: boolean, commandSource?: PlaybackCommandSource): Promise<void>
  previous(commandSource?: PlaybackCommandSource): Promise<void>
  addToQueueNext(track: TrackInfo): void
  /** 选中的一批歌接着播放；返回 null 表示没有放进去，原因已经提示过 */
  addTracksToQueueNext(tracks: TrackInfo[]): Promise<QueueBatchResult | null>
  addToQueueEnd(track: TrackInfo): void
  /** 返回 false 表示没有开播、队列没动；房间接管时只表示请求已经交出去 */
  playAll(tracks: TrackInfo[], requestedTrackId?: string, requestedPlaylistKey?: string, localPlaylistId?: string): boolean
  shufflePlay(tracks: TrackInfo[], localPlaylistId?: string): boolean
  playQueueItem(index: number, commandSource?: PlaybackCommandSource): Promise<void>
  moveQueueItem(fromIndex: number, toIndex: number, expectedQueue?: readonly TrackInfo[]): boolean
  removeFromQueue(index: number): void
  clearQueue(): (() => void) | null
  toggleRepeatMode(): Promise<void>
  toggleShuffle(): Promise<void>
  cyclePlayMode(): Promise<void>
}

interface ModeState {
  repeatMode: Ref<RepeatMode>
  shuffleEnabled: Ref<boolean>
}

const NEXT_REPEAT: Record<RepeatMode, RepeatMode> = { off: 'all', all: 'one', one: 'off' }
// 与本地循环顺序一致：顺序 -> 列表循环 -> 单曲循环 -> 随机 -> 顺序
const NEXT_PLAY_MODE: Record<RepeatMode | 'shuffle', [RepeatMode, boolean]> = {
  off: ['all', false],
  all: ['one', false],
  one: ['off', true],
  shuffle: ['off', false],
}

function settled(run: () => void): Promise<void> {
  run()
  return Promise.resolve()
}

/** 接管时交给房间并返回 lan 的结果，否则执行本地操作 */
function route<T>(viaLan: (lan: LanTakeoverHandlers) => T, local: () => T): T {
  const lan = lanTakeover()
  return lan ? viaLan(lan) : local()
}

function playAllIndex(tracks: TrackInfo[], requestedTrackId?: string, requestedPlaylistKey?: string): number {
  const index = tracks.findIndex(item => item.id === requestedTrackId
    && (requestedPlaylistKey === undefined || (item.playlistKey ?? '') === requestedPlaylistKey))
  return Math.max(0, index)
}

function shuffled(tracks: TrackInfo[]): TrackInfo[] {
  const result = [...tracks]
  for (let i = result.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [result[i], result[j]] = [result[j], result[i]]
  }
  return result
}

/**
 * 局域网一起听接管期间，队列与切歌操作都转成房间请求（见 lanTakeover）。
 * 参数原样透传给本地实现，默认值仍由本地实现决定
 */
export function createLanRouting(local: LocalQueueActions, modes: ModeState) {
  return {
    next: (...args: Parameters<LocalQueueActions['next']>) =>
      route(lan => settled(() => lan.next()), () => local.next(...args)),
    previous: (...args: Parameters<LocalQueueActions['previous']>) =>
      route(lan => settled(() => lan.previous()), () => local.previous(...args)),
    addToQueueNext: (track: TrackInfo) => route(lan => lan.addNext(track), () => local.addToQueueNext(track)),
    addTracksToQueueNext: (tracks: TrackInfo[]) => {
      const seen = new Set<string>()
      const keyOf = (track: TrackInfo) => `${track.id}|${resolveBiliVideoSkipCid(track) ?? ''}`
      const songs = tracks.filter(track => !seen.has(keyOf(track)) && !!seen.add(keyOf(track)))
      return route(lan => lan.addAllNext(songs), () => local.addTracksToQueueNext(songs))
    },
    addToQueueEnd: (...args: Parameters<LanTakeoverHandlers['addEnd']>) =>
      route(lan => lan.addEnd(...args), () => local.addToQueueEnd(args[0])),
    playAll: (...args: Parameters<LocalQueueActions['playAll']>) => route(
      lan => { lan.playQueue(args[0], playAllIndex(args[0], args[1], args[2])); return true },
      () => local.playAll(...args),
    ),
    shufflePlay: (...args: Parameters<LocalQueueActions['shufflePlay']>) => route(
      lan => {
        if (args[0].length) lan.playQueue(shuffled(args[0]), 0)
        return args[0].length > 0
      },
      () => local.shufflePlay(...args),
    ),
    playQueueItem: (...args: Parameters<LocalQueueActions['playQueueItem']>) =>
      route(lan => settled(() => lan.playQueueItem(args[0])), () => local.playQueueItem(...args)),
    moveQueueItem: (...args: Parameters<LocalQueueActions['moveQueueItem']>) =>
      route(lan => { lan.move(args[0], args[1]); return true }, () => local.moveQueueItem(...args)),
    removeFromQueue: (index: number) => route(lan => lan.remove(index), () => local.removeFromQueue(index)),
    // 房间的队列归主持人，本机恢复不了
    clearQueue: () => route(lan => { lan.clear(); return null }, () => local.clearQueue()),
    toggleRepeatMode: () => route(
      lan => settled(() => lan.setMode(NEXT_REPEAT[modes.repeatMode.value], modes.shuffleEnabled.value)),
      () => local.toggleRepeatMode(),
    ),
    toggleShuffle: () => route(
      lan => settled(() => lan.setMode(modes.repeatMode.value, !modes.shuffleEnabled.value)),
      () => local.toggleShuffle(),
    ),
    cyclePlayMode: () => route(
      lan => settled(() => lan.setMode(...NEXT_PLAY_MODE[modes.shuffleEnabled.value ? 'shuffle' : modes.repeatMode.value])),
      () => local.cyclePlayMode(),
    ),
  }
}

/** 局域网房间按计划时刻对齐，任何人变速都会和其他成员越走越远 */
export function effectivePlaybackRate(speed: number, syncMultiplier: number | null): number {
  if (lanTakeover()) return 1
  return Math.max(0.1, Math.min(4, speed * (syncMultiplier ?? 1)))
}

export interface LanPlaybackSnapshot {
  tracks: TrackInfo[]
  index: number
  playing: boolean
  repeat: RepeatMode
  shuffle: boolean
  /** 不在队列里的当前曲目（清空队列后仍在播放的那首）；队列里有对应条目时以条目为准 */
  current?: TrackInfo | null
  /** 这份队列是本机刚要求整队换上的；和原来的歌相同或是其中几首时，光看前后对比看不出来 */
  replaced?: boolean
  generation: number | null
  positionMs?: number | null
  /** 离开房间后交还本地播放：引擎里还是房间音频，下次播放必须重新装载 */
  detached?: boolean
}

/** 播放器内部的位置时钟与请求代际，留在 player store 里由它自己维护 */
export interface LanAdoptionHooks {
  setRenderedPosition(positionMs: number): void
  commitBackendPosition(positionMs: number): void
  adoptGeneration(generation: number, trackKey: string | null): void
  markNeedsReload(value: boolean): void
  /** 系统媒体会话读的是后端元数据镜像，房间换歌不经过本地提交曲目，要单独推送 */
  publishMetadata(track: TrackInfo): void
  startClock(): void
  stopClock(): void
}

type AdoptionState = Pick<PlayerCoreState, 'queue' | 'queueEpoch' | 'queueIndex' | 'queueSelectionNeedsPlayback' | 'nextQueueOffset' | 'repeatMode' | 'shuffleEnabled' | 'shuffleBag'
  | 'shuffleHistory' | 'shuffleFuture' | 'currentTrack' | 'durationMs' | 'hasPlaybackSession' | 'isLoadingAudio' | 'isPlaying'>

/**
 * 局域网房间驱动的显示状态：队列、当前曲目和播放态都以房间为准；
 * 引擎代际交给事件过滤，后端推送的位置才会被采纳
 */
export function createLanAdoption(core: AdoptionState, hooks: LanAdoptionHooks) {
  function adoptQueue(snapshot: LanPlaybackSnapshot, current: TrackInfo | null) {
    if (snapshot.replaced || isQueueReplacement(core.queue.value, snapshot.tracks)) core.queueEpoch.value++
    core.queue.value = snapshot.tracks
    core.queueIndex.value = current ? snapshot.index : -1
    core.queueSelectionNeedsPlayback.value = false
    core.nextQueueOffset.value = 1
    core.repeatMode.value = snapshot.repeat
    core.shuffleEnabled.value = snapshot.shuffle
    // 房间队列已经是播放顺序：随机模式下前后历史就是队列本身，展示顺序与房间一致
    const order = snapshot.tracks.map((_, i) => i)
    core.shuffleBag.value = []
    core.shuffleHistory.value = snapshot.shuffle ? order.slice(0, Math.max(0, snapshot.index)) : []
    core.shuffleFuture.value = snapshot.shuffle ? order.slice(snapshot.index + 1).reverse() : []
  }

  function adoptTrack(snapshot: LanPlaybackSnapshot, current: TrackInfo | null, trackChanged: boolean) {
    core.currentTrack.value = current
    if (!current || trackChanged) {
      core.durationMs.value = current?.durationMs ?? 0
      hooks.setRenderedPosition(snapshot.positionMs ?? 0)
    }
    if (current && trackChanged) hooks.publishMetadata(current)
    core.hasPlaybackSession.value = !!current
    core.isLoadingAudio.value = false
    if (snapshot.detached) hooks.markNeedsReload(!!current)
  }

  function adoptPlaying(snapshot: LanPlaybackSnapshot, trackChanged: boolean) {
    if (typeof snapshot.positionMs === 'number' && (!snapshot.playing || trackChanged)) {
      hooks.commitBackendPosition(snapshot.positionMs)
    }
    if (snapshot.playing === core.isPlaying.value) return
    core.isPlaying.value = snapshot.playing
    if (snapshot.playing) hooks.startClock()
    else hooks.stopClock()
  }

  function adoptLanPlayback(snapshot: LanPlaybackSnapshot) {
    const current = snapshot.tracks[snapshot.index] ?? snapshot.current ?? null
    const trackChanged = core.currentTrack.value?.id !== current?.id
    adoptQueue(snapshot, current)
    adoptTrack(snapshot, current, trackChanged)
    // 与本机装载时同一种键，收藏和歌词时长的「已装载」判断才认得房间里的歌
    if (snapshot.generation !== null) hooks.adoptGeneration(snapshot.generation, current ? loadedPlaybackTrackKey(current) : null)
    adoptPlaying(snapshot, trackChanged)
  }

  return { adoptLanPlayback }
}
