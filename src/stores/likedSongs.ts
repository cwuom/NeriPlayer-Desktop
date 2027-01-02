import { defineStore } from 'pinia'
import { ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type { TrackInfo } from '@/stores/player'
import { useRecommendStore } from '@/stores/recommend'
import { useToastStore } from '@/stores/toast'
import i18n from '@/i18n'
import { FAVORITES_PLAYLIST_NAMES, isFavoritesPlaylist } from '@/modules/library/localPlaylists'
import { resolveBiliPartCid, resolveBiliVideoReference } from '@/modules/playback/biliVideoParts'
import { isBiliVideoSkipTrack } from '@/modules/playback/biliVideoSkip'
import { useBiliVideoPartsStore, type BiliCollectionIdentity } from '@/stores/biliVideoParts'
import { originalOf } from '@/modules/mods/app/labels'
import { createLogger } from '@/utils/logger'
import { runPageWork } from '@/modules/persistence/pageWork'

const log = createLogger('liked-songs')

interface PlaylistInfo {
  id: number
  name: string
  track_count?: number
}

type LikedTrack = Pick<TrackInfo, 'id' | 'album' | 'source' | 'syncPayload' | 'playlistKey'>

/** 后端给每次加歌写上的标识，撤销时凭它只拿掉那一次加的 */
interface MemberMark {
  deviceId: string
  counter: number
}

const DEFAULT_LIKED_PLAYLIST_NAME = FAVORITES_PLAYLIST_NAMES[0]

export const useLikedSongsStore = defineStore('likedSongs', () => {
  const likedPlaylistId = ref<number | null>(null)
  const likedTracks = ref<LikedTrack[]>([])
  const isLoading = ref(false)
  const isReady = ref(false)
  /** 最近一次读成了。读成了又没有收藏歌单，说明用户还没收藏过歌 */
  const isLoaded = ref(false)

  let loadPromise: Promise<boolean> | null = null
  let queuedLoad: Promise<boolean> | null = null
  /** 每收到一次歌单变化就加一；读完时没再变，内容才算最新 */
  let changes = 0
  let loadedChanges = -1
  let toggles: Promise<unknown> = Promise.resolve()
  let unlistenPlaylistsChanged: UnlistenFn | null = null

  function inferTrackSource(trackId: string) {
    if (trackId.startsWith('netease:')) return 'netease'
    if (trackId.startsWith('qq:')) return 'qq'
    if (trackId.startsWith('bilibili:')) return 'bilibili'
    if (trackId.startsWith('youtube:')) return 'youtube'
    if (trackId.startsWith('subsonic:')) return 'subsonic'
    if (trackId.startsWith('mod:')) return 'mod'
    return 'local'
  }

  function toBackendTrack(shown: TrackInfo) {
    const track = originalOf(shown)
    return {
      id: track.id,
      title: track.title,
      artist: track.artist,
      album: track.album || '',
      duration_ms: track.durationMs || 0,
      cover_url: track.coverUrl || null,
      url: track.audioUrl || '',
      source: inferTrackSource(track.id),
      added_at: Math.max(0, Math.round(track.addedAt || 0)),
      sync_payload: track.syncPayload ?? null,
      playlist_key: track.playlistKey ?? null,
    }
  }

  function getNeteaseSongId(track: TrackInfo) {
    if (!track.id.startsWith('netease:')) return null
    const id = Number.parseInt(track.id.replace('netease:', ''), 10)
    return Number.isFinite(id) ? id : null
  }

  /** 只用来判断收没收藏，不要歌名和歌词：几百首歌的歌词有好几 MB，每次歌单变化都会重读 */
  async function readLikedTracks(id: number) {
    const tracks = await invoke<Array<{ id: string; album: string; source?: string; sync_payload?: TrackInfo['syncPayload']; playlist_key?: string }>>('get_playlist_tracks', { id, identityOnly: true })
    likedTracks.value = tracks.map(track => ({
      id: track.id, album: track.album, source: track.source,
      syncPayload: track.sync_payload, playlistKey: track.playlist_key,
    }))
  }

  async function loadLikedPlaylist() {
    if (loadPromise) return loadPromise

    loadPromise = (async () => {
      const readChanges = changes
      isLoading.value = true
      try {
        const playlists = await invoke<PlaylistInfo[]>('list_playlists')
        const liked = playlists.find(isFavoritesPlaylist)
        if (!liked) {
          likedPlaylistId.value = null
          likedTracks.value = []
        } else {
          likedPlaylistId.value = liked.id
          await readLikedTracks(liked.id)
        }
        loadedChanges = readChanges
        isLoaded.value = true
        return true
      } catch (e) {
        log.error('loadLikedPlaylist:', e)
        isLoaded.value = false
        return false
      } finally {
        isReady.value = true
        isLoading.value = false
        loadPromise = null
      }
    })()

    return loadPromise
  }

  /** 正在进行的读取可能早于刚才的改动，等它结束后再读一次；多次改动合并成一次 */
  function reloadAfterChange() {
    if (!loadPromise) return loadLikedPlaylist()
    queuedLoad ??= loadPromise.then(() => {
      queuedLoad = null
      return loadLikedPlaylist()
    })
    return queuedLoad
  }

  /** 一直在听变化通知，并且最后一次通知之后读过，就不用再读。
   *  红心显示的也是这份内容，点下去是收藏还是取消，要和用户看到的一致 */
  const isCurrent = () => !!unlistenPlaylistsChanged && loadedChanges === changes

  async function ensureLikedPlaylist() {
    if (likedPlaylistId.value !== null) return likedPlaylistId.value

    // 后端以固定 id -1001 创建，和 Android 的"我喜欢的音乐"是同一个同步歌单
    const favorites = await invoke<PlaylistInfo>('ensure_favorites_playlist', { name: DEFAULT_LIKED_PLAYLIST_NAME })
    likedPlaylistId.value = favorites.id
    // 期间完成的同步可能已经带来了收藏，有曲目时重新读取，免得已收藏的歌显示成未收藏
    if (favorites.track_count) {
      await readLikedTracks(favorites.id)
    } else {
      likedTracks.value = []
    }
    return favorites.id
  }

  function findLikedTrack(
    track: LikedTrack,
    includeWhole = false,
    video = resolveBiliVideoReference(track),
    cid = resolveBiliPartCid(track),
  ) {
    if (!video) return likedTracks.value.find(item => item.id === track.id && resolveBiliPartCid(item) === cid)
    return likedTracks.value.find(item => {
      const itemCid = resolveBiliPartCid(item)
      if (itemCid !== cid && !(includeWhole && itemCid === null)) return false
      const candidate = resolveBiliVideoReference(item)
      return !!candidate && ((video.bvid != null && video.bvid === candidate.bvid)
        || (video.avid != null && video.avid === candidate.avid))
    })
  }

  function isTrackLiked(track?: TrackInfo | null, includeWhole = false) {
    return !!track && !!findLikedTrack(track, includeWhole)
  }

  function requestToggleTrack(track?: TrackInfo | null) {
    if (!track?.id) return
    // 查分 P、建收藏歌单都要等待，从托盘或快捷键收藏时页面要留到写完
    void runPageWork(() => useBiliVideoPartsStore().requestCollection(track, (target, identity) => {
      void runPageWork(() => toggleTrack(target, identity))
    }, (target, video) => !!findLikedTrack(target, false, video)))
  }

  /** 写完以重读到的内容为准，不在本地拼结果：分 P 的歌单键由后端生成，别的入口也可能同时在改，
   *  按晚到的回执去改列表会盖掉更新的内容 */
  async function writeAndReload<T>(write: () => Promise<T>): Promise<T> {
    const before = changes
    const result = await write()
    // 变化通知比回执先到时，重读已经开始甚至读完，等它就行
    if (changes === before) {
      changes++
      await reloadAfterChange()
    } else if (loadedChanges !== changes) {
      await (queuedLoad ?? loadLikedPlaylist())
    }
    return result
  }

  /** 逐个执行：上一次写完并重读之后，才能判断这一次是收藏还是取消 */
  function inTurn<T>(change: () => Promise<T>): Promise<T> {
    const run = toggles.then(change)
    toggles = run.catch(() => undefined)
    return run
  }

  const toggleTrack = (track: TrackInfo, identity?: BiliCollectionIdentity) => inTurn(() => applyToggle(track, identity))

  /** 一次收藏多首，已经收藏过的不动。返回新收藏的每一首的标识；没读到收藏或没写成时抛出。
   *  `keepAddedAt` 时按歌曲自带的加入时间排，否则都算刚收藏 */
  const addFavorites = (tracks: readonly TrackInfo[], keepAddedAt = false) => inTurn(async (): Promise<MemberMark[]> => {
    if (!isCurrent() && !await (queuedLoad ?? loadLikedPlaylist())) throw new Error('favorites are not readable')
    const savedIds = new Set(likedTracks.value.map(track => track.id))
    // 除了 B 站的分 P，id 不同就不是同一首，几百首歌不用逐首比对整张歌单
    const isSaved = (track: TrackInfo) =>
      (savedIds.has(track.id) || !!resolveBiliVideoReference(track)) && isTrackLiked(track)
    const songs = tracks.filter(track => !isSaved(track)).map(toBackendTrack)
    if (songs.length === 0) return []
    const playlistId = await ensureLikedPlaylist()
    return writeAndReload(() => invoke<MemberMark[]>('add_tracks_with_marks', { playlistId, tracks: songs, keepAddedAt }))
  })

  /** 只拿掉那一次收藏进去的，返回拿掉了几首；期间取消后又收藏的、别的设备也收藏过的都留着 */
  const undoAddFavorites = (marks: readonly MemberMark[]) => inTurn(async (): Promise<number> => {
    const playlistId = likedPlaylistId.value
    if (playlistId === null) return 0
    return writeAndReload(() => invoke<number>('take_back_marked_tracks', { playlistId, marks }))
  })

  async function applyToggle(track: TrackInfo, identity?: BiliCollectionIdentity) {
    if (!isCurrent() && !await (queuedLoad ?? loadLikedPlaylist())) return false
    const cid = resolveBiliPartCid(track) ?? identity?.singlePageCid
    const existing = findLikedTrack(track, false, identity?.video, cid)
      ?? (identity?.allowWholeFavorite ? findLikedTrack(track, true, identity.video, cid) : undefined)
    const shouldLike = !existing
    const neteaseSongId = getNeteaseSongId(track)

    try {
      if (shouldLike) {
        const playlistId = await ensureLikedPlaylist()
        await writeAndReload(() => invoke('add_to_playlist', { playlistId, track: toBackendTrack(track) }))
      } else if (likedPlaylistId.value !== null) {
        const trackId = existing.playlistKey || (!isBiliVideoSkipTrack(existing) ? existing.id : '')
        if (!trackId) return false
        const playlistId = likedPlaylistId.value
        await writeAndReload(() => invoke('remove_from_playlist', { playlistId, trackId }))
      }
      if (neteaseSongId !== null) {
        // 网易云端红心上报失败（会话失效/业务码非 200）不能静默：本地已收藏但云端未同步，
        // 两端红心会无提示地漂移，明确提示用户（CL-2）
        useRecommendStore()
          .toggleLikeSong(neteaseSongId, shouldLike)
          .then((ok) => {
            if (!ok) {
              useToastStore().show(
                i18n.global.t('player.like_cloud_sync_failed'),
                'info',
              )
            }
          })
          .catch(() => {
            useToastStore().show(
              i18n.global.t('player.like_cloud_sync_failed'),
              'info',
            )
          })
      }
      return true
    } catch (e) {
      log.error('toggleLikedTrack:', e)
      await loadLikedPlaylist()
      return false
    }
  }

  async function start() {
    if (!unlistenPlaylistsChanged) {
      try {
        unlistenPlaylistsChanged = await listen('playlists-changed', () => {
          changes++
          void reloadAfterChange()
        })
      } catch (e) {
        log.error('listen playlists-changed for liked songs:', e)
      }
    }
    await loadLikedPlaylist()
  }

  function stop() {
    if (unlistenPlaylistsChanged) {
      unlistenPlaylistsChanged()
      unlistenPlaylistsChanged = null
    }
  }

  return {
    likedPlaylistId,
    likedTracks,
    isLoading,
    isReady,
    isLoaded,
    loadLikedPlaylist,
    isTrackLiked,
    requestToggleTrack,
    toggleTrack,
    addFavorites,
    undoAddFavorites,
    start,
    stop,
  }
})
