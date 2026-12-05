/**
 * 局域网一起听（对齐 Android LAN 协议 v9）：房间会话、同步起播和媒体中继都在后端，
 * 这里只保存界面状态、把本地操作转成房间请求，并在主控上为房间解析音源
 */
import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import i18n from '@/i18n'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import { useListenTogetherStore } from '@/stores/listenTogether'
import { createLogger } from '@/utils/logger'
import type { TrackInfo } from '@/types/track'
import { createLanPlayerBridge } from './bridge'
import { toLanTrack } from './tracks'
import {
  EMPTY_LAN_STATE, LAN_NICKNAME_MAX_LENGTH,
  type LanHostSourceRequest, type LanNearbyRoom, type LanPermissions, type LanPresentation,
  type LanPublishedSource, type LanQueueEdit, type LanUiState,
} from './types'

const log = createLogger('lan')
const DEFAULT_PERMISSIONS: LanPermissions = { playPause: true, seek: true, volume: false }

export function isValidLanNickname(value: string): boolean {
  const trimmed = value.trim()
  return trimmed.length > 0 && trimmed.length <= LAN_NICKNAME_MAX_LENGTH
}

/** 手动加入接受 IP、IP:端口和 ws/http 地址，端口缺省时由后端报错 */
export function normalizeLanAddress(value: string): string | null {
  const trimmed = value.trim()
  if (!trimmed) return null
  const withoutScheme = trimmed.replace(/^(ws|http):\/\//i, '').replace(/\/.*$/, '')
  if (!/^(\[[0-9a-f:]+\]|[a-z0-9.-]+):\d{1,5}$/i.test(withoutScheme)) return null
  const port = Number(withoutScheme.slice(withoutScheme.lastIndexOf(':') + 1))
  return port >= 1 && port <= 65535 ? withoutScheme : null
}

export const useLanStore = defineStore('lan', () => {
  const state = ref<LanUiState>({ ...EMPTY_LAN_STATE })
  const nearby = ref<LanNearbyRoom[]>([])
  const discovering = ref(false)
  const presentation = ref<LanPresentation | null>(null)
  const starting = ref(false)
  const hostTracks = new Map<string, TrackInfo>()
  let initialized = false

  const active = computed(() => state.value.phase !== 'IDLE')
  const room = computed(() => state.value.room)
  const members = computed(() => room.value?.members ?? [])
  const self = computed(() => members.value.find(member => member.clientId === state.value.selfId) ?? null)
  const permissions = computed<LanPermissions>(() => ({ ...DEFAULT_PERMISSIONS, ...(room.value?.permissions ?? {}) }))
  const isHost = computed(() => state.value.hosting)
  const canControlPlayback = computed(() => isHost.value || permissions.value.playPause)
  const canEditQueue = computed(() => isHost.value || permissions.value.seek)
  const canSetGroupVolume = computed(() => isHost.value || permissions.value.volume)
  const playback = computed(() => room.value?.playback ?? {})
  const queue = computed(() => room.value?.queue ?? null)
  const nickname = computed({
    get: () => useListenTogetherStore().nickname,
    set: (value: string) => { useListenTogetherStore().nickname = value },
  })

  const toast = () => useToastStore()
  const t = (key: string, params?: Record<string, unknown>) => i18n.global.t(key, params ?? {})

  function errorText(code: string | null | undefined): string {
    if (!code) return ''
    const key = `lan.errors.${code}`
    const text = t(key)
    return text === key ? t('lan.errors.UNKNOWN', { code }) : text
  }

  const bridge = createLanPlayerBridge({ state, presentation, hostTracks, request, editQueue })

  function applyState(next: LanUiState) {
    const wasActive = active.value
    const previousError = state.value.error
    state.value = next
    if (next.error && next.error !== previousError && next.error !== 'LOADING' && next.error !== 'NETWORK') {
      toast().error(errorText(next.error))
    }
    if (!wasActive && active.value) bridge.attach()
    syncRoomVolume(next)
    if (wasActive && !active.value) {
      presentation.value = null
      bridge.detach()
      hostTracks.clear()
    }
  }

  // 房间里的本机音量就是本机播放器音量：房间改了跟着改，本机调了上报给房间
  let roomVolume: number | null = null
  function syncRoomVolume(next: LanUiState) {
    const self = next.room?.members?.find(member => member.clientId === next.selfId)
    roomVolume = self ? (self.volume ?? 1) : null
    const player = usePlayerStore()
    if (roomVolume !== null && Math.abs(player.volume - roomVolume) > 0.001) void player.setVolume(roomVolume)
  }

  async function init() {
    if (initialized) return
    initialized = true
    watch(() => usePlayerStore().volume, (value) => {
      const selfId = state.value.selfId
      if (!active.value || !selfId || roomVolume === null || Math.abs(value - roomVolume) <= 0.001) return
      roomVolume = value
      setVolume(value, selfId)
    })
    await listen<LanUiState>('lan:state', event => applyState(event.payload))
    await listen<LanNearbyRoom[]>('lan:nearby', event => { nearby.value = event.payload })
    await listen<LanPresentation | null>('lan:presentation', event => { presentation.value = event.payload })
    await listen<LanHostSourceRequest>('lan:host_source', event => { void resolveHostSource(event.payload) })
    try {
      applyState(await invoke<LanUiState>('lan_state'))
    } catch (error) {
      log.warn('lan state unavailable', error)
    }
  }

  async function run(command: string, args: Record<string, unknown> = {}): Promise<boolean> {
    try {
      await invoke(command, args)
      return true
    } catch (error) {
      const code = typeof error === 'string' ? error : (error as { message?: string })?.message
      toast().error(errorText(code || 'NETWORK'))
      return false
    }
  }

  async function host(name: string) {
    if (!isValidLanNickname(name) || starting.value) return
    const player = usePlayerStore()
    const current = player.currentTrack
    if (!current) { toast().error(errorText('SOURCE')); return }
    starting.value = true
    try {
      hostTracks.clear()
      const tracks = []
      let currentIndex = -1
      for (const [index, item] of player.queue.entries()) {
        const track = await toLanTrack(item)
        if (!track) continue
        if (index === player.queueIndex) currentIndex = tracks.length
        hostTracks.set(track.stableKey, item)
        tracks.push(track)
      }
      if (currentIndex < 0) {
        const track = await toLanTrack(current)
        if (!track) { toast().error(errorText('SOURCE')); return }
        hostTracks.set(track.stableKey, current)
        tracks.splice(0, 0, track)
        currentIndex = 0
      }
      bridge.rememberLocalSession()
      await run('lan_host', {
        request: {
          name: name.trim(),
          tracks,
          currentIndex,
          positionSeconds: player.livePositionMs() / 1000,
          playing: player.isPlaying,
          repeatMode: player.repeatMode === 'one' ? 1 : player.repeatMode === 'all' ? 2 : 0,
          shuffleEnabled: player.shuffleEnabled,
        },
      })
    } finally {
      starting.value = false
    }
  }

  async function join(address: string, roomId: string | null, name: string) {
    if (!isValidLanNickname(name) || starting.value) return
    starting.value = true
    try {
      bridge.rememberLocalSession()
      await run('lan_join', { address, roomId, name: name.trim() })
    } finally {
      starting.value = false
    }
  }

  async function leave() {
    await run('lan_leave')
  }

  async function setDiscovery(enabled: boolean) {
    if (discovering.value === enabled) return
    discovering.value = enabled
    if (!enabled) nearby.value = []
    try {
      await invoke('lan_discovery', { enabled })
    } catch (error) {
      discovering.value = false
      log.warn('lan discovery failed', error)
      if (enabled) toast().error(errorText('DISCOVERY'))
    }
  }

  function request(intent: string, track: unknown, positionSeconds: number) {
    if (!canControlPlayback.value && intent !== 'SEEK' && intent !== 'NEXT') {
      toast().error(errorText('DENIED'))
      return
    }
    if ((intent === 'SEEK' || intent === 'NEXT') && !canEditQueue.value) {
      toast().error(errorText('DENIED'))
      return
    }
    void run('lan_request_playback', { intent, track, positionSeconds })
  }

  function editQueue(edit: LanQueueEdit) {
    if (!canEditQueue.value) { toast().error(errorText('DENIED')); return }
    void run('lan_queue_edit', { edit: { baseRevision: queue.value?.revision ?? 0, ...edit } })
  }

  function setPermissions(next: Partial<LanPermissions>) {
    void run('lan_set_permissions', { permissions: { ...permissions.value, ...next } })
  }

  function setVolume(value: number, member: string | null = null) {
    void run('lan_set_volume', { value: Math.min(1, Math.max(0, value)), member })
  }

  function nudge(delta: number) {
    void run('lan_nudge', { delta: Math.round(delta) })
  }

  function resync() {
    void run('lan_sync')
  }

  /** 主控为房间准备音源：本地文件交路径，在线曲目解析出完整直链交给后端中继 */
  async function resolveHostSource(requestPayload: LanHostSourceRequest) {
    const { generation, track } = requestPayload
    const player = usePlayerStore()
    const known = hostTracks.get(track.stableKey) ?? bridge.resolveKnownTrack(track)
    try {
      let source: LanPublishedSource | null = null
      const coverUrl = known?.coverUrl?.startsWith('http') ? known.coverUrl : null
      if (known && (known.source === 'local' || known.id.startsWith('local:')) && known.audioUrl) {
        source = { kind: 'file', path: known.audioUrl }
      } else if (known) {
        const urls = await player.resolveShareableStreamUrls(known)
        const url = urls[0]?.split('#')[0]
        if (url) source = { kind: 'url', url }
      }
      if (!source) throw new Error('SOURCE')
      await invoke('lan_publish_source', { generation, source, coverUrl })
    } catch (error) {
      log.warn('lan host source failed', error)
      await invoke('lan_source_failed', { generation, code: 'SOURCE' }).catch(() => {})
    }
  }

  return {
    state, nearby, discovering, presentation, starting, nickname,
    active, room, members, self, permissions, isHost, canControlPlayback, canEditQueue, canSetGroupVolume,
    playback, queue,
    init, host, join, leave, setDiscovery, request, editQueue, setPermissions, setVolume, nudge, resync,
    errorText,
  }
})
