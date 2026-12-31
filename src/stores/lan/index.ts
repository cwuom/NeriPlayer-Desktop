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
import { fetchServerAudioSource } from '@/modules/server/audioSource'
import { isServerTrack } from '@/modules/server/serverSong'
import type { TrackInfo } from '@/types/track'
import { createLanPlayerBridge } from './bridge'
import { inPlaybackOrder, isLocalFile, REPEAT_TO_WIRE, toLanQueue, toLanTrack, type LanQueueMapping } from './tracks'
import {
  EMPTY_LAN_STATE, LAN_NICKNAME_MAX_LENGTH,
  type LanHostSourceRequest, type LanNearbyRoom, type LanPermissions, type LanPresentation,
  type LanPublishedSource, type LanQueueEdit, type LanUiState,
} from './types'

const log = createLogger('lan')
const DEFAULT_PERMISSIONS: LanPermissions = { playPause: true, seek: true, volume: false }
// 加载中和断线重连期间由房间界面自己展示，不弹提示
const QUIET_ERRORS = new Set(['LOADING', 'NETWORK'])

function freshError(next: string | null | undefined, previous: string | null | undefined): next is string {
  return !!next && next !== previous && !QUIET_ERRORS.has(next)
}

/** 主控建房：房间队列取本机队列；当前曲目不在可共享的队列里时单独放到队首 */
async function hostQueue(queue: readonly TrackInfo[], queueIndex: number, current: TrackInfo | null): Promise<LanQueueMapping | null> {
  if (!current) return null
  const mapped = await toLanQueue(queue, queueIndex, () => true)
  if (mapped.currentIndex >= 0) return mapped
  const track = await toLanTrack(current)
  if (!track) return null
  mapped.sources.set(track.stableKey, current)
  mapped.tracks.unshift(track)
  mapped.currentIndex = 0
  return mapped
}

/** 有的格式能播但探测不了，只有文件本身打不开才算读不了 */
function isReadableFile(path: string): Promise<boolean> {
  return invoke('get_local_audio_info', { path }).then(() => true, error => !String(error).startsWith('IO error'))
}

/**
 * 与本机播放一致：下载过就用下载的文件，服务器断开时房间照样能听；
 * 移动硬盘没接上时清单仍留着记录，文件读不了就改向服务器取
 */
async function serverSongSource(song: TrackInfo): Promise<LanPublishedSource> {
  const downloaded = usePlayerStore().downloadedTrackForPlayback(song)?.filePath
  if (downloaded && await isReadableFile(downloaded)) return { kind: 'file', path: downloaded }
  return { kind: 'url', url: (await fetchServerAudioSource(song.id)).url }
}

/** 主控为房间准备音源：本地文件交路径，在线曲目解析出完整直链交给后端中继 */
async function publishableSource(known: TrackInfo | null): Promise<LanPublishedSource | null> {
  if (!known) return null
  if (isLocalFile(known)) return { kind: 'file', path: known.audioUrl }
  if (isServerTrack(known)) return serverSongSource(known)
  const urls = await usePlayerStore().resolveShareableStreamUrls(known)
  const url = urls[0]?.split('#')[0]
  return url ? { kind: 'url', url } : null
}

function httpCover(track: TrackInfo | null): string | null {
  const cover = track?.coverUrl
  return cover?.startsWith('http') ? cover : null
}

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
  let discoveryChange: Promise<unknown> = Promise.resolve()
  let discoveryRequest = 0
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
  // 本机挂起（睡眠定时、拔耳机）的成员可以用播放键恢复自己这台设备，与 allowed() 一致
  const canTogglePlayback = computed(() => canControlPlayback.value || state.value.audioSuspended)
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

  const bridge = createLanPlayerBridge({ state, presentation, hostTracks, request, editQueue, editQueueInOrder, suspend })

  function applyState(next: LanUiState) {
    const wasActive = active.value
    const previousError = state.value.error
    state.value = next
    if (freshError(next.error, previousError)) toast().error(errorText(next.error))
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
    await listen<boolean>('lan:track_end', event => { if (active.value) void usePlayerStore().stopLanAtTrackEnd(event.payload) })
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
    starting.value = true
    try {
      const order = inPlaybackOrder(player.queue, player.queueIndex, player.queueDisplayIndices, player.queueDisplayCurrentIndex)
      const mapped = await hostQueue(order.tracks, order.index, player.currentTrack)
      if (!mapped) { toast().error(errorText('SOURCE')); return }
      hostTracks.clear()
      mapped.sources.forEach((item, key) => hostTracks.set(key, item))
      bridge.rememberLocalSession()
      const started = await run('lan_host', {
        generationFloor: player.playbackGenerationFloor(),
        request: {
          name: name.trim(),
          tracks: mapped.tracks,
          currentIndex: mapped.currentIndex,
          positionSeconds: player.livePositionMs() / 1000,
          playing: player.isPlaying,
          repeatMode: REPEAT_TO_WIRE[player.repeatMode],
          shuffleEnabled: player.shuffleEnabled,
        },
      })
      // 建房被拒时会话没有开始，留下的条目会让之后以成员身份入房被当成主控
      if (!started && !active.value) hostTracks.clear()
    } finally {
      starting.value = false
    }
  }

  async function join(address: string, roomId: string | null, name: string) {
    if (!isValidLanNickname(name) || starting.value) return
    starting.value = true
    try {
      if (!active.value) hostTracks.clear()
      bridge.rememberLocalSession()
      await run('lan_join', { address, roomId, name: name.trim(), generationFloor: usePlayerStore().playbackGenerationFloor() })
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
    const request = ++discoveryRequest
    if (!enabled) nearby.value = []
    try {
      // 进出页面很快时开关连着发出，按顺序执行才不会关了又被较早的开启重新打开
      const change = discoveryChange.then(() => invoke('lan_discovery', { enabled }))
      discoveryChange = change.catch(() => {})
      await change
    } catch (error) {
      log.warn('lan discovery failed', error)
      // 之后又切换过，界面以最后一次的结果为准
      if (request !== discoveryRequest) return
      discovering.value = false
      if (enabled) toast().error(errorText('DISCOVERY'))
    }
  }

  function allowed(intent: string): boolean {
    if (intent === 'SEEK' || intent === 'NEXT') return canEditQueue.value
    // 本机挂起时的播放键只恢复这台设备，不需要房间权限
    return canControlPlayback.value || (state.value.audioSuspended && (intent === 'TOGGLE' || intent === 'PLAY_PAUSE'))
  }

  function request(intent: string, track: unknown, positionSeconds: number) {
    if (!allowed(intent)) {
      toast().error(errorText('DENIED'))
      return
    }
    void run('lan_request_playback', { intent, track, positionSeconds })
  }

  function editQueue(...edits: LanQueueEdit[]): boolean {
    if (!canEditQueue.value) { toast().error(errorText('DENIED')); return false }
    const baseRevision = queue.value?.revision ?? 0
    // 命令在后端并发执行，前一条收下了再交下一条，先后才不会乱
    void (async () => {
      for (const edit of edits) {
        if (!await run('lan_queue_edit', { edit: { baseRevision, ...edit } })) return
      }
    })()
    return true
  }

  /** 先后有讲究的一批改动，前一条交出去了再交下一条；没有权限或没交出去时返回 false */
  async function editQueueInOrder(edits: LanQueueEdit[]): Promise<boolean> {
    if (!canEditQueue.value) { toast().error(errorText('DENIED')); return false }
    for (const edit of edits) {
      if (!await run('lan_queue_edit', { edit: { baseRevision: queue.value?.revision ?? 0, ...edit } })) return false
    }
    return true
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

  function suspend() {
    void run('lan_suspend')
  }

  async function resolveHostSource(requestPayload: LanHostSourceRequest) {
    const { request, track } = requestPayload
    const known = hostTracks.get(track.stableKey) ?? bridge.resolveKnownTrack(track)
    try {
      const source = await publishableSource(known)
      if (!source) throw new Error('SOURCE')
      await invoke('lan_publish_source', { request, source, coverUrl: httpCover(known) })
    } catch (error) {
      log.warn('lan host source failed', error)
      await invoke('lan_source_failed', { request, code: 'SOURCE' }).catch(() => {})
    }
  }

  return {
    state, nearby, discovering, presentation, starting, nickname,
    active, room, members, self, permissions, isHost, canControlPlayback, canTogglePlayback, canEditQueue, canSetGroupVolume,
    playback, queue,
    init, host, join, leave, setDiscovery, request, editQueue, setPermissions, setVolume, nudge, resync,
    errorText,
  }
})
