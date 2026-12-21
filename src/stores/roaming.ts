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
  /** 每次换号 +1：账号摘要里只有昵称和头像，两个账号可能一样 */
  const accountRevision = ref(0)
  /** 页面释放或重新加载前的场景，等登录状态查完再接回 */
  let pendingRestore: RoamingSession | null = preloadedUserData()?.trayRestore?.snapshot.playback.roaming ?? null

  const port: RoamingPlayerPort = {
    queueIds: () => player.queue.map(track => track.id),
    currentId: () => player.currentTrack?.id ?? null,
    remaining: () => {
      const current = player.queueDisplayCurrentIndex
      return current < 0 ? null : player.queueDisplayIndices.length - 1 - current
    },
    accountKey: () => auth.netease.loggedIn ? String(accountRevision.value) : null,
    play: songs => player.playAll(songs),
    append: songs => songs.forEach(song => player.addToQueueEnd(song)),
    turnOffHeartbeat: () => { if (player.heartbeatEnabled) player.setHeartbeatEnabled(false, { restoreQueue: false }) },
  }

  function failureText(failure: RoamingFailure, error: unknown): string {
    if (failure === 'empty') return t('roaming.failed_empty')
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

  // 电台空闲时不跟踪队列；在播时队列内容、当前歌、剩余数量或账号任一变化都重新检查
  watch(() => state.value.mode && {
    queue: port.queueIds(), current: port.currentId(), remaining: port.remaining(), account: port.accountKey(),
  }, () => station.check())

  function restorePending() {
    const saved = pendingRestore
    pendingRestore = null
    const mode = saved && roamingModeById(saved.modeId)
    if (mode && auth.netease.loggedIn) station.restore(mode, saved.songIds)
  }

  // 登录状态查完之前账号都显示未登录，这时接回会被当成已经退出
  if (auth.statusChecked) restorePending()
  else watch(() => auth.statusChecked, restorePending, { once: true })

  function handleAuthChanged(event: Event) {
    const { platform, accountChanged } = (event as CustomEvent<AuthChangedDetail>).detail
    if (platform === 'netease' && accountChanged) accountRevision.value++
  }
  window.addEventListener(AUTH_CHANGED_EVENT, handleAuthChanged)
  onScopeDispose(() => window.removeEventListener(AUTH_CHANGED_EVENT, handleAuthChanged))

  return {
    activeMode, starting, activeTitle, start, stop,
    /** 轻量模式释放页面、页面重新加载时交出去；还没接回的照原样再交一次 */
    session: () => pendingRestore ?? station.session(),
  }
})
