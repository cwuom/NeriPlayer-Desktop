import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import { defineStore } from 'pinia'
import { invoke } from '@tauri-apps/api/core'
import i18n from '@/i18n'
import { normalizeHomeSection } from '@/modules/library/neteaseHome'
import { roamingModeById, roamingModeTitleKey, type RoamingMode } from '@/modules/netease/roamingModes'
import {
  RoamingStation, type RoamingFailure, type RoamingPlayerPort, type RoamingSession, type RoamingState,
} from '@/modules/netease/roamingStation'
import { runPageWork } from '@/modules/persistence/pageWork'
import { preloadedUserData } from '@/modules/persistence/userData'
import { neteaseFailureText, parseNeteaseFailure } from '@/modules/search/neteaseFailure'
import { AUTH_CHANGED_EVENT, useAuthStore, type AuthChangedDetail } from '@/stores/auth'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import { createLogger } from '@/utils/logger'
import type { TrackInfo } from '@/types/track'

const log = createLogger('roaming')
const LOGIN_REQUIRED_CODE = 301

async function fetchRoamingBatch(mode: RoamingMode): Promise<TrackInfo[]> {
  const raw = await runPageWork(() =>
    invoke<unknown>('get_netease_roaming_songs', { mode: mode.mode, subMode: mode.subMode }))
  return normalizeHomeSection(raw, 'songs').songs
}

/** 全应用共用一个漫游电台：首页卡片和播放页入口看到的是同一份状态 */
export const useRoamingStore = defineStore('roaming', () => {
  const player = usePlayerStore()
  const auth = useAuthStore()
  const t = i18n.global.t
  const state = shallowRef<RoamingState>({ mode: null, starting: false })
  /** 每次换号 +1：账号标识要等资料补齐才有，昵称和头像又可能重复 */
  const accountRevision = ref(0)
  /** 页面释放或重新加载前的场景，等确认了登录状态再接回 */
  let pendingRestore: RoamingSession | null = preloadedUserData()?.trayRestore?.snapshot.playback.roaming ?? null
  const restoredQueueEpoch = player.queueEpoch

  const port = {
    queueIds: () => player.queue.map(track => track.id),
    queueEpoch: () => player.queueEpoch,
    currentId: () => player.currentTrack?.id ?? null,
    remaining: player.remainingInQueue,
    dislikes: { blocks: player.isDisliked, blockedKeys: player.dislikedKeys, settle: (held, used) => player.settleDislikes(held, used) },
    accountKey: () => auth.netease.loggedIn ? String(accountRevision.value) : null,
    play: (songs: TrackInfo[]) => player.playAll(songs),
    append: (songs: TrackInfo[], stillWanted: () => boolean) => songs.forEach(song => player.addToQueueEnd(song, stillWanted)),
    turnOffHeartbeat: () => { if (player.heartbeatEnabled) player.setHeartbeatEnabled(false, { restoreQueue: false }) },
  } satisfies RoamingPlayerPort

  function failureText(failure: RoamingFailure, error: unknown): string {
    if (failure === 'empty') return t('roaming.failed_empty')
    if (failure === 'all_disliked') return t('roaming.failed_all_disliked')
    if (failure === 'not_played') return t('roaming.failed_not_played')
    if (parseNeteaseFailure(error)?.code === LOGIN_REQUIRED_CODE) return t('roaming.failed_login')
    const reason = neteaseFailureText(error)
    return t('roaming.failed_generic', {
      error: reason ? t(reason.key, reason.params) : error instanceof Error ? error.message : String(error ?? ''),
    })
  }

  const station = new RoamingStation(port, {
    fetchBatch: fetchRoamingBatch,
    onState: next => { state.value = next },
    onFailure: (failure, error) => {
      log.warn('roaming failed:', failure, error)
      useToastStore().error(failureText(failure, error))
    },
  })

  const activeMode = computed(() => state.value.mode)
  const starting = computed(() => state.value.starting)
  const activeTitle = computed(() => state.value.mode ? t(roamingModeTitleKey(state.value.mode)) : '')

  function start(mode: RoamingMode) {
    if (!auth.netease.loggedIn) {
      useToastStore().error(t('roaming.failed_login'))
      return
    }
    pendingRestore = null
    void station.start(mode)
  }

  function stop() {
    station.stop()
  }

  // 在播时队列内容、当前歌、剩余数量或账号任一变化都重新检查；
  // 空闲时只看队列有没有整个换掉，局域网主控可能过了时限才换上这批歌
  watch(() => state.value.mode ? {
    queue: port.queueIds(), epoch: port.queueEpoch(), current: port.currentId(), remaining: port.remaining(), account: port.accountKey(),
    dislikes: player.dislikeRevision,
  } : `${player.queueEpoch}:${player.queue.length}`, () => station.check())

  // 心动和漫游都会自己往队列里加歌，同时开着会混在一起；后开的那个算数
  watch(() => player.heartbeatEnabled, enabled => { if (enabled) station.stop() })

  /** 等待接回期间队列被换掉，或者开了心动，之前的场景就不该再接回 */
  function savedSession(): RoamingSession | null {
    return player.queueEpoch === restoredQueueEpoch && !player.heartbeatEnabled ? pendingRestore : null
  }

  function restorePending() {
    const saved = savedSession()
    pendingRestore = null
    const mode = saved && roamingModeById(saved.modeId)
    if (mode && auth.netease.loggedIn) station.restore(mode, saved.songIds)
  }

  // 登录状态没确认之前账号都显示未登录，这时接回会被当成已经退出；查询失败也不算确认，留着等下一次
  if (auth.statusConfirmed) restorePending()
  else watch(() => auth.statusConfirmed, restorePending, { once: true })

  function handleAuthChanged(event: Event) {
    const { platform, accountChanged } = (event as CustomEvent<AuthChangedDetail>).detail
    if (platform !== 'netease' || !accountChanged) return
    accountRevision.value++
    // 之前的场景是上一个账号的推荐
    pendingRestore = null
  }
  window.addEventListener(AUTH_CHANGED_EVENT, handleAuthChanged)
  onScopeDispose(() => window.removeEventListener(AUTH_CHANGED_EVENT, handleAuthChanged))

  return {
    activeMode, starting, activeTitle, start, stop,
    /** 轻量模式释放页面、页面重新加载时交出去；还没接回的照原样再交一次 */
    session: () => savedSession() ?? station.session(),
  }
})
