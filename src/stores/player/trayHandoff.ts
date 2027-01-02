// 轻量模式：主页面释放前交出播放会话，从托盘重建后接回仍在播放的原生引擎；页面重新加载（F5）走同一条路径
import { computed, type Ref } from 'vue'
import { preloadedUserData } from '@/modules/persistence/userData'
import type { AudioInfo } from '@/modules/playback/playbackAudioInfo'
import { biliAutoSkipMayApply, type BiliVideoSkipRule, type BiliVideoSkipTarget } from '@/modules/playback/biliVideoSkip'
import { loadedPlaybackTrackKey as playbackTrackKey } from '@/modules/playback/playbackRequest'
import type { LocalPlaylistSourceSnapshot, TrayPlaybackState, TrayRestore } from '@/modules/playback/playerState'
import type { HeartbeatSession } from '@/modules/playback/heartbeat'
import type { TrackInfo } from '@/types/track'
import type { PlayerCoreState } from './types'

export interface LoadedPlaybackSource {
  downloadPath: string | null
  resolvedAt: number
}

/** 播放请求代次与已装载的来源由 store 的闭包变量持有，这里只经访问器读写 */
export interface TrayRequestAccess {
  token: () => number
  loadedToken: () => number
  needsReload: () => boolean
  needsFreshUrl: () => boolean
  source: () => LoadedPlaybackSource
  markNeedsReload: () => void
  markNeedsFreshUrl: () => void
  /** 接回原引擎：之后的位置、曲终和 seek 都沿用原请求代次 */
  adopt: (generation: number, source: LoadedPlaybackSource) => void
  /** 接不回引擎：作废旧页面的请求并停声 */
  abandon: () => void
}

export interface TrayHandoffContext extends PlayerCoreState {
  audioInfo: Ref<AudioInfo | null>
  isPlayingFromDownload: Ref<boolean>
  isPlayingFromCache: Ref<boolean>
  currentStreamUrl: Ref<string | null>
  loadedPlaybackTrackKey: Ref<string | null>
  currentBiliVideoSkipTarget: Ref<BiliVideoSkipTarget | null>
  /** 起播看门狗还在等进度 */
  startupPending: Readonly<Ref<boolean>>
  /** 正在改写或删除的音频文件，响应式 */
  audioFileMutations: ReadonlyMap<string, unknown>
  biliSkipRules: () => readonly BiliVideoSkipRule[]
  request: TrayRequestAccess
  localPlaylistSource: {
    snapshot: () => LocalPlaylistSourceSnapshot | null
    restore: (saved: LocalPlaylistSourceSnapshot | null) => void
  }
  currentRenderedPosition: () => number
  selectedTrackPosition: () => number
  setRenderedPosition: (position: number) => number
  startInterpolationFromRenderedPosition: () => void
  pendingReplayIndex: () => number
  insertQueueNext: (track: TrackInfo) => void
  heartbeatSession: () => HeartbeatSession
  restoreHeartbeatState: (fromTray: HeartbeatSession | null) => void
  setResolvedStreamUrls: (urls: string[]) => void
  prepareBiliVideoSkipTrack: (track: TrackInfo, generation: number) => void
  playbackRate: () => number
  maybePrefetchNext: () => void
  readPlaybackAudioInfo: (generation: number) => void
  applyPersistedSettings: () => Promise<void>
}

// 原生端在曲终前 15 秒重建页面（playback_ticker.rs）。这里留得更长，页面回来后不会又被释放
const NEXT_TRACK_KEEP_MS = 20_000

export function createTrayHandoff(ctx: TrayHandoffContext) {
  const { queue, queueIndex, currentTrack, request } = ctx

  /** 快放完了：下一首由页面接着放，重建页面会让两首歌之间多停顿约一秒 */
  const nearTrackEnd = computed(() => ctx.isPlaying.value && ctx.durationMs.value > 0
    && ctx.durationMs.value - ctx.positionMs.value <= NEXT_TRACK_KEEP_MS * ctx.playbackRate())

  /** 当前曲目已不在队列的当前槽位上（清空队列、删掉当前项后它仍在播放），数据库里找不回它 */
  function detachedTrack(): TrackInfo | null {
    const track = currentTrack.value
    if (!track) return null
    const slot = queue.value[queueIndex.value]
    return slot && playbackTrackKey(slot) === playbackTrackKey(track) ? null : track
  }

  function trayPlaybackState(): TrayPlaybackState {
    const track = currentTrack.value
    const loaded = !request.needsReload() && request.loadedToken() === request.token()
    const source = request.source()
    // 停着的是已被移出队列的那首，选中的替代歌曲还没播过：引擎和进度都不属于它
    const replacementSelected = ctx.queueSelectionNeedsPlayback.value && !ctx.isPlaying.value
    return {
      trackKey: track && playbackTrackKey(track),
      detachedTrack: detachedTrack(),
      generation: loaded && !replacementSelected ? request.token() : null,
      needsFreshUrl: request.needsFreshUrl() && !replacementSelected,
      positionMs: replacementSelected ? ctx.selectedTrackPosition() : ctx.currentRenderedPosition(),
      repeatMode: ctx.repeatMode.value,
      shuffleEnabled: ctx.shuffleEnabled.value,
      shuffleBag: ctx.shuffleBag.value,
      shuffleHistory: ctx.shuffleHistory.value,
      shuffleFuture: ctx.shuffleFuture.value,
      replayCurrentNext: ctx.pendingReplayIndex() >= 0,
      audioInfo: ctx.audioInfo.value,
      downloadPath: source.downloadPath,
      fromCache: ctx.isPlayingFromCache.value,
      streamUrl: ctx.currentStreamUrl.value,
      resolvedAt: source.resolvedAt,
      localPlaylistSource: ctx.localPlaylistSource.snapshot(),
      heartbeat: ctx.heartbeatSession(),
    }
  }

  /**
   * 起播看门狗和 B 站自动跳过都由页面里的计时器、进度回调执行，原生端不会在那些时刻唤醒页面；
   * 它们生效期间页面不能释放，快放完时也一样。改标签、删文件时播放会先停下，写完由页面接着播，也要等它结束
   */
  function needsPageForPlayback(): boolean {
    if (ctx.startupPending.value || ctx.audioFileMutations.size > 0 || nearTrackEnd.value) return true
    const track = currentTrack.value
    return !!track && biliAutoSkipMayApply(
      track, ctx.biliSkipRules(), ctx.currentBiliVideoSkipTarget.value, ctx.settings.biliSponsorBlockEnabled,
    )
  }

  function restoreDetachedTrack(saved: TrayPlaybackState) {
    if (!saved.detachedTrack) return
    currentTrack.value = saved.detachedTrack
    queueIndex.value = -1
    ctx.hasPlaybackSession.value = true
    request.markNeedsReload()
  }

  function restoreQueueOrder(saved: TrayPlaybackState) {
    ctx.repeatMode.value = saved.repeatMode
    ctx.shuffleEnabled.value = saved.shuffleEnabled
    ctx.shuffleBag.value = saved.shuffleBag
    ctx.shuffleHistory.value = saved.shuffleHistory
    ctx.shuffleFuture.value = saved.shuffleFuture
    ctx.localPlaylistSource.restore(saved.localPlaylistSource)
    if (saved.replayCurrentNext && currentTrack.value) ctx.insertQueueNext(currentTrack.value)
    // 关着「记住播放模式」时冷启动不恢复心动；托盘重建要接着补歌，插进来的歌也还归心动管
    ctx.restoreHeartbeatState(saved.heartbeat ?? null)
  }

  function adoptEngine(track: TrackInfo, generation: number, restore: TrayRestore) {
    const saved = restore.snapshot.playback
    request.adopt(generation, { downloadPath: saved.downloadPath, resolvedAt: saved.resolvedAt })
    ctx.loadedPlaybackTrackKey.value = saved.trackKey
    ctx.isPlayingFromDownload.value = !!saved.downloadPath
    ctx.isPlayingFromCache.value = saved.fromCache
    ctx.currentStreamUrl.value = saved.streamUrl
    if (saved.streamUrl) ctx.setResolvedStreamUrls([saved.streamUrl])
    ctx.audioInfo.value = saved.audioInfo
    ctx.durationMs.value = restore.durationMs || track.durationMs
    ctx.setRenderedPosition(restore.positionMs)
    // 引擎标记曲终时已停止输出，前端仍需接收最后一次曲终通知来推进队列。
    ctx.isPlaying.value = restore.isPlaying || restore.ended
    if (restore.isPlaying) ctx.startInterpolationFromRenderedPosition()
    ctx.prepareBiliVideoSkipTrack(track, generation)
    if (!saved.audioInfo) ctx.readPlaybackAudioInfo(generation)
    // 预取结果随旧页面一起没了，重新备好下一首
    if (restore.isPlaying) ctx.maybePrefetchNext()
  }

  /** 返回是否接回了引擎 */
  function restoreTrayPlayback(restore: TrayRestore): boolean {
    const saved = restore.snapshot.playback
    restoreDetachedTrack(saved)
    const track = currentTrack.value
    if (saved.trackKey !== (track && playbackTrackKey(track))) return false
    restoreQueueOrder(saved)
    if (!track) return false
    const generation = saved.generation
    if (generation === null || generation !== restore.loadedGeneration) {
      ctx.setRenderedPosition(saved.positionMs)
      if (saved.needsFreshUrl) request.markNeedsFreshUrl()
      return false
    }
    adoptEngine(track, generation, restore)
    return true
  }

  /** 从托盘重建或重新加载的页面接回原引擎；冷启动照常应用持久化的音效与播放设置 */
  function restoreOnStartup() {
    const restore = preloadedUserData()?.trayRestore
    if (!restore) {
      void ctx.applyPersistedSettings()
      return
    }
    // 重新加载可能发生在切歌加载途中：旧请求稍后会自己出声，上一首也可能还在淡出，而界面显示的是暂停
    if (!restoreTrayPlayback(restore) && restore.pageReload) request.abandon()
  }

  return { trayPlaybackState, needsPageForPlayback, restoreOnStartup }
}
