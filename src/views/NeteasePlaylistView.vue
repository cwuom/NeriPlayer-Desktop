<script setup lang="ts">
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import { ref, computed, onMounted, type Ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { useAuthStore } from '@/stores/auth'
import { useDownloadStore } from '@/stores/download'
import { useShownPlaylist } from '@/stores/mods/app/lists'
import { useDelayedFlag } from '@/composables/useDelayedFlag'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import AddToPlaylistDialog from '@/components/AddToPlaylistDialog.vue'
import PlaylistSortButton from '@/components/library/PlaylistSortButton.vue'
import PlaylistSortDetail from '@/components/library/PlaylistSortDetail.vue'
import TrackListHeader from '@/components/library/TrackListHeader.vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import ModContextMenu from '@/components/mods/app/ModContextMenu.vue'
import ExpandableText from '@/components/ui/ExpandableText.vue'
import TrackSelectionToolbar from '@/components/TrackSelectionToolbar.vue'
import LocateTrackFab from '@/components/LocateTrackFab.vue'
import { usePlaylistSort } from '@/composables/library/usePlaylistSort'
import { useSelectionActions } from '@/composables/selection/useSelectionActions'
import { useTrackSelection } from '@/composables/useTrackSelection'
import { useTrackActivation } from '@/composables/useTrackActivation'
import { useLocateCurrentTrack } from '@/composables/useLocateCurrentTrack'
import { useIncrementalList } from '@/composables/useIncrementalList'
import {
  createContextMenuItem,
  type ContextMenuActionItem,
  type ContextMenuItem,
} from '@/utils/contextMenu'
import {
  neteasePlaylistCacheKey,
  playlistDetailCacheKey,
  previewCachedDetail,
  writePlaylistDetailCache,
} from '@/modules/library/playlistDetailCache'
import { recordPlaylistOpen } from '@/modules/library/playlistUsage'
import { usePlaylistFavorite } from '@/composables/usePlaylistFavorite'
import { formatTrackDuration as formatDuration } from '@/utils/timeFormat'
import { asArray, asRecord, dig } from '@/utils/json'
import { resolveNeteaseCover } from '@/utils/neteaseCover'
import { formatStorageSize } from '@/utils/storage'
import { neteaseAddedTimes, wholePlaylistWithTimes, type NeteaseAddedTimes } from '@/modules/netease/playlistImport'
import { canQueueNeteaseCloudTracks, neteaseCloudCoverUrl } from '@/modules/netease/cloudSongs'
import { onNeteaseAccountChanged, useNeteaseCloudSongs } from '@/composables/useNeteaseCloudSongs'

// 云盘不是歌单，但展示与操作对齐歌单详情（对齐 Android NeteaseCloudScreen），复用这个页面
const props = defineProps<{ isAlbum?: boolean; isCloud?: boolean }>()
const route = useRoute()
const router = useRouter()
const player = usePlayerStore()
const { onTrackClick, onTrackDoubleClick } = useTrackActivation()
const auth = useAuthStore()
const downloadStore = useDownloadStore()
const { t, locale } = useI18n()

const cloud = useNeteaseCloudSongs()
// 页面开着时换了网易云账号，不能继续显示、操作上一个账号的云盘
if (props.isCloud) onNeteaseAccountChanged(() => void cloud.switchAccount())
const isLoading: Ref<boolean> = props.isCloud ? cloud.loading : ref(true)
// 慢加载才显示 spinner，避免快速加载时一闪而过（UI-016）
const isLoadingSlow = useDelayedFlag(isLoading)
const error: Ref<string | null> = props.isCloud ? cloud.error : ref<string | null>(null)
const playlistName = ref('')
const coverUrl = ref('')
const trackCount = ref(0)
const playCount = ref(0)
const description = ref('')
const creator = ref('')
const searchQuery = ref('')

/** 不写进曲目：收藏的歌单快照会比较添加时间，写进去会让每张收藏都重新上传一遍 */
const addedTimes = ref<NeteaseAddedTimes>({})
const tracks: Ref<TrackInfo[]> = props.isCloud ? cloud.tracks : ref<TrackInfo[]>([])
// 云盘翻页没完成时列表只是前缀，整列播放会把队列截断
const canPlayWholeList = computed(() => !props.isCloud || canQueueNeteaseCloudTracks(tracks.value.length > 0, cloud.incomplete.value))
const {
  incomplete: cloudIncomplete, loadingMore: cloudLoadingMore, refreshing: cloudRefreshing,
  loginRequired: cloudLoginRequired, failed: cloudFailed,
} = cloud
const cloudBusy = computed(() => isLoading.value || cloudRefreshing.value || cloudLoadingMore.value)
const cloudStatusText = computed(() => {
  if (cloudLoadingMore.value) return t('library.netease_cloud_loading_more')
  if (cloudRefreshing.value) return t('library.cloud_refreshing')
  if (cloudIncomplete.value) return t('library.netease_cloud_incomplete_hint')
  return cloudFailed.value ? t('library.cloud_refresh_failed') : ''
})
const heroCoverUrl = computed(() => (props.isCloud ? neteaseCloudCoverUrl(tracks.value) : coverUrl.value))
const cloudSummary = computed(() => (cloud.maxBytes.value > 0
  ? t('library.netease_cloud_summary', {
      count: cloud.totalCount.value,
      used: formatStorageSize(cloud.usedBytes.value),
      max: formatStorageSize(cloud.maxBytes.value),
    })
  : t('player.track_count', { count: cloud.totalCount.value })))

interface NeteaseDetailCache {
  playlistName: string
  coverUrl: string
  trackCount: number
  playCount: number
  description: string
  creator: string
  tracks: TrackInfo[]
  /** 旧版存下的缓存里没有 */
  addedTimes?: NeteaseAddedTimes
}

function applyDetailCache(cache: NeteaseDetailCache) {
  playlistName.value = cache.playlistName
  coverUrl.value = cache.coverUrl
  trackCount.value = cache.trackCount
  playCount.value = cache.playCount
  description.value = cache.description
  creator.value = cache.creator
  tracks.value = cache.tracks
  addedTimes.value = cache.addedTimes ?? {}
}

function saveDetailCache(cacheKey: string) {
  writePlaylistDetailCache<NeteaseDetailCache>(cacheKey, {
    playlistName: playlistName.value,
    coverUrl: coverUrl.value,
    trackCount: trackCount.value,
    playCount: playCount.value,
    description: description.value,
    creator: creator.value,
    tracks: tracks.value,
    addedTimes: addedTimes.value,
  })
}

// 收藏歌单（对齐 Android 详情页顶栏的收藏按钮）
// 后端补全曲目有批次失败时只拿到一部分，这种结果不能当收藏快照
const detailIncomplete = ref(false)
const favoriteReady = computed(() => !props.isCloud && !error.value && !detailIncomplete.value && !!playlistName.value)
const {
  isFavorite: isFavoritePlaylist,
  busy: favoriteBusy,
  toggle: toggleFavorite,
  syncLoaded: syncFavorite,
} = usePlaylistFavorite(
  () => (favoriteReady.value
    ? {
        source: props.isAlbum ? 'neteaseAlbum' : 'netease',
        id: String(route.params.id),
        name: playlistName.value,
        coverUrl: coverUrl.value,
        trackCount: trackCount.value || tracks.value.length,
        subtitle: creator.value || undefined,
      }
    : null),
  () => tracks.value,
)

// 专辑页没有排序按钮，又可能和歌单同号，键要分开
const playlistSort = usePlaylistSort(props.isCloud ? 'netease:cloud' : `${props.isAlbum ? 'netease-album' : 'netease'}:${String(route.params.id)}`)
/** 模组整理过的样子，没有模组要整理时就是原来那一份。云盘不是歌单，不交给模组 */
const arrangedTracks = props.isCloud ? tracks : useShownPlaylist(() => ({
  source: 'netease', id: `${props.isAlbum ? 'album-' : ''}${String(route.params.id)}`, title: playlistName.value,
}), () => tracks.value)
const shownTracks = playlistSort.apply(arrangedTracks, track => addedTimes.value[track.id])
const filteredTracks = computed(() => filterAndRank(searchQuery.value, shownTracks.value, trackSearchTokens))

// 大歌单分块渲染（网易云歌单可达上千行，一次性渲染在 WebKitGTK 上卡顿）
const { visibleItems: visibleTracks, onScroll: onTrackListScroll, ensureIndex: ensureTrackIndex } =
  useIncrementalList(() => filteredTracks.value)

const {
  selectionMode,
  selectedIds,
  selectedItems: selectedTracks,
  visibleSelectedCount,
  allVisibleSelected,
  enterSelectionMode,
  leaveSelectionMode,
  toggleSelected,
  toggleSelectAllVisible,
  invertSelectionVisible,
} = useTrackSelection(shownTracks, filteredTracks)
const { playSelectedNext, favoriteSelected, finishSelection } = useSelectionActions(selectedTracks, leaveSelectionMode, importedSelection)

/** 选中了整张歌单时带上网易云的加入时间，否则为 null */
function importedSelection() {
  return wholePlaylistWithTimes(selectedTracks.value, arrangedTracks.value, addedTimes.value)
}

// 总时长
const totalDuration = computed(() => {
  const totalMs = tracks.value.reduce((sum, t) => sum + (t.durationMs || 0), 0)
  return formatTotalDuration(totalMs)
})

// 定位到当前播放
const viewRef = ref<HTMLElement | null>(null)
const currentRowKey = computed(() => {
  const id = player.currentTrack?.id
  if (!id) return null
  return filteredTracks.value.some(item => item.id === id) ? id : null
})
const { fabVisible: locateFabVisible, locate: locateCurrentTrack } = useLocateCurrentTrack({
  containerRef: viewRef,
  currentKey: currentRowKey,
  suppressed: selectionMode,
  ensureRendered: key => {
    const index = filteredTracks.value.findIndex(item => item.id === key)
    return ensureTrackIndex(index)
  },
})

function formatTotalDuration(ms: number): string {
  const totalMin = Math.floor(ms / 60000)
  if (totalMin >= 60) {
    const h = Math.floor(totalMin / 60)
    const m = totalMin % 60
    return `${h}${t('common.hour_short')} ${m}${t('common.minute_short')}`
  }
  return `${totalMin}${t('common.minute_short')}`
}

function detailCacheKey(id: number): string | null {
  return props.isAlbum
    ? playlistDetailCacheKey('netease-album', id)
    : neteasePlaylistCacheKey(id, auth.netease, auth.statusConfirmed)
}

async function loadDetail() {
  if (props.isCloud) {
    playlistName.value = t('library.netease_cloud_title')
    await cloud.reload()
    return
  }
  const id = Number(route.params.id)
  if (!id) return

  const cacheKey = detailCacheKey(id)
  isLoading.value = true
  error.value = null
  detailIncomplete.value = false
  const cached = cacheKey === null ? null : previewCachedDetail<NeteaseDetailCache>(cacheKey, (detail) => {
    applyDetailCache(detail)
    isLoading.value = false
  })

  try {
    if (props.isAlbum) {
      const data = await invoke<unknown>('get_album_detail', { albumId: id })
      cached?.markFresh()
      const album = asRecord(dig(data, 'album')) ?? {}
      playlistName.value = String(album.name || '')
      const albumCover = resolveNeteaseCover(
        album.picUrl,
        album.blurPicUrl,
        album.picUrl_str,
        album.coverImgUrl,
        album.pic,
      )
      coverUrl.value = albumCover
      description.value = String(album.description || '')
      creator.value = String(dig(album, 'artist', 'name') || '')

      tracks.value = asArray(dig(data, 'songs')).map(s => ({
        id: `netease:${String(dig(s, 'id'))}`,
        title: String(dig(s, 'name') || ''),
        artist: asArray(dig(s, 'ar')).map(a => dig(a, 'name')).join(' / '),
        album: String(dig(s, 'al', 'name') || album.name || ''),
        durationMs: Number(dig(s, 'dt')) || 0,
        // 专辑曲目 al.picUrl 常为空，回退到专辑封面
        coverUrl: resolveNeteaseCover(dig(s, 'al', 'picUrl'), dig(s, 'al', 'pic'), albumCover) || albumCover,
        audioUrl: '',
      }))
      trackCount.value = tracks.value.length
    } else {
      const data = await invoke<unknown>('get_netease_playlist_detail', { playlistId: id })
      cached?.markFresh()
      detailIncomplete.value = dig(data, '_neriTracksIncomplete') === true
      const pl = asRecord(dig(data, 'playlist')) ?? {}
      playlistName.value = String(pl.name || '')
      coverUrl.value = resolveNeteaseCover(pl.coverImgUrl, pl.picUrl, pl.cover)
      trackCount.value = Number(pl.trackCount) || 0
      playCount.value = Number(pl.playCount) || 0
      description.value = String(pl.description || '')
      creator.value = String(dig(pl, 'creator', 'nickname') || '')
      addedTimes.value = neteaseAddedTimes(pl)

      tracks.value = asArray(pl.tracks).map(s => ({
        id: `netease:${String(dig(s, 'id'))}`,
        title: String(dig(s, 'name') || ''),
        artist: asArray(dig(s, 'ar')).map(a => dig(a, 'name')).join(' / '),
        album: String(dig(s, 'al', 'name') || ''),
        durationMs: Number(dig(s, 'dt')) || 0,
        coverUrl: resolveNeteaseCover(dig(s, 'al', 'picUrl'), dig(s, 'al', 'pic')),
        audioUrl: '',
      }))
    }
    // 缓存不记完整性：残缺结果写进去，下次预览会被当成完整列表拿去收藏。
    // 请求期间换了账号时，分不清雷达歌单是给哪个账号的，也不写
    if (!detailIncomplete.value && cacheKey !== null && cacheKey === detailCacheKey(id)) saveDetailCache(cacheKey)
    recordOpen(id)
    // 离场动画期间旧页面还活着，route 已指向新歌单：只在仍停留在本歌单时刷新收藏
    if (Number(route.params.id) === id && !detailIncomplete.value) syncFavorite()
  } catch (e) {
    if (await cached?.shown()) recordOpen(id)
    else error.value = String(e ?? '') || t('player.load_failed')
  } finally {
    isLoading.value = false
  }
}

function recordOpen(id: number) {
  recordPlaylistOpen({
    source: props.isAlbum ? 'neteaseAlbum' : 'netease',
    id,
    name: playlistName.value,
    coverUrl: coverUrl.value,
    trackCount: trackCount.value || tracks.value.length,
  })
}

function playAll() {
  if (shownTracks.value.length === 0 || !canPlayWholeList.value) return
  player.playAll(shownTracks.value)
}

function shufflePlay() {
  if (shownTracks.value.length === 0 || !canPlayWholeList.value) return
  player.shufflePlay(shownTracks.value)
}

function playTrack(track: TrackInfo) {
  if (selectionMode.value) {
    toggleSelected(track.id)
    return
  }
  // 搜索只用来定位歌曲：点击后仍按完整列表排队，从这首开始播放，不把队列缩成搜索结果
  if (!canPlayWholeList.value) return
  player.playAll(shownTracks.value, track.id)
}

function playSelected() {
  if (selectedTracks.value.length === 0) return
  player.playAll(selectedTracks.value)
  leaveSelectionMode()
}

function queueSelected() {
  for (const track of selectedTracks.value) player.addToQueueEnd(track)
  leaveSelectionMode()
}

// 紧凑计数随界面语言：中文 1.5亿 / 1.2万，英文 150M / 12K
const playCountFormat = computed(() => new Intl.NumberFormat(locale.value, { notation: 'compact', maximumFractionDigits: 1 }))
function formatPlayCount(count: number): string {
  return playCountFormat.value.format(count)
}

// 曲目右键菜单
const trackMenu = ref<{ show: boolean; x: number; y: number; track: TrackInfo | null }>({
  show: false, x: 0, y: 0, track: null,
})
const showAddToPlaylist = ref(false)
const addToPlaylistTarget = ref<TrackInfo | null>(null)
const addToPlaylistTargets = ref<TrackInfo[]>([])
const addToPlaylistKeepsTimes = ref(false)

function openTrackMenu(e: MouseEvent, track: TrackInfo) {
  if (selectionMode.value) {
    toggleSelected(track.id)
    return
  }
  const btn = e.currentTarget as HTMLElement
  const rect = btn.getBoundingClientRect()
  let x = rect.left - 204
  if (x < 8) x = rect.right + 4
  trackMenu.value = { show: true, x, y: rect.top, track }
}

function openTrackContextMenu(e: MouseEvent, track: TrackInfo) {
  if (selectionMode.value) {
    toggleSelected(track.id)
    return
  }
  trackMenu.value = {
    show: true,
    x: e.clientX,
    y: e.clientY,
    track,
  }
}

function closeTrackMenu() {
  trackMenu.value.show = false
}

function openAddToPlaylist(track: TrackInfo) {
  closeTrackMenu()
  addToPlaylistTarget.value = track
  addToPlaylistTargets.value = []
  addToPlaylistKeepsTimes.value = false
  showAddToPlaylist.value = true
}

function openBatchAddToPlaylist() {
  if (selectedTracks.value.length === 0) return
  closeTrackMenu()
  addToPlaylistTarget.value = null
  const imported = importedSelection()
  addToPlaylistTargets.value = imported ?? [...selectedTracks.value]
  addToPlaylistKeepsTimes.value = !!imported
  showAddToPlaylist.value = true
}

function downloadSelected() {
  const targets = [...selectedTracks.value]
  leaveSelectionMode()
  for (const track of targets) void downloadStore.downloadTrack(track)
}

function addToQueueNext(track: TrackInfo) {
  closeTrackMenu()
  player.addToQueueNext(track)
}

function addToQueueEnd(track: TrackInfo) {
  closeTrackMenu()
  player.addToQueueEnd(track)
}

function downloadTaskStatusText(status?: string) {
  switch (status) {
    case 'resolving': return t('download.resolving')
    case 'downloading': return t('download.downloading')
    case 'cancelling': return t('download.cancelling')
    case 'cancelled': return t('download.cancelled')
    case 'error': return t('download.download_failed')
    case 'already_exists': return t('download.already_exists')
    default: return t('download.downloading')
  }
}

function trackDownloadLabel(track: TrackInfo) {
  const task = downloadStore.downloading.get(track.id)
  if (task) return downloadTaskStatusText(task.status)
  if (downloadStore.isDownloaded(track.id)) return t('download.redownload')
  return t('download.download')
}

function isTrackDownloadDisabled(track: TrackInfo) {
  return downloadStore.isDownloading(track.id)
}

async function handleTrackDownload(track: TrackInfo) {
  closeTrackMenu()
  if (isTrackDownloadDisabled(track)) return
  if (downloadStore.isDownloaded(track.id)) {
    await downloadStore.redownloadTrack(track)
  } else {
    await downloadStore.downloadTrack(track)
  }
}

const trackMenuItems = computed<ContextMenuItem[]>(() => {
  const track = trackMenu.value.track
  return [
    createContextMenuItem(t('common.multi_select'), { id: 'select', icon: 'checklist' }),
    createContextMenuItem(t('player.play_next'), { id: 'play-next', icon: 'queue_play_next' }),
    createContextMenuItem(t('player.add_to_queue'), { id: 'add-to-queue', icon: 'add_to_queue' }),
    createContextMenuItem(t('player.add_to_playlist'), { id: 'add-to-playlist', icon: 'playlist_add' }),
    createContextMenuItem(
      track ? trackDownloadLabel(track) : t('download.download'),
      {
        id: 'download',
        icon: 'download',
        disabled: !track || isTrackDownloadDisabled(track),
      },
    ),
  ]
})

function handleTrackMenuClick(item: ContextMenuActionItem) {
  const track = trackMenu.value.track
  if (!track) return

  switch (item.id) {
    case 'select':
      closeTrackMenu()
      enterSelectionMode(track)
      break
    case 'play-next':
      addToQueueNext(track)
      break
    case 'add-to-queue':
      addToQueueEnd(track)
      break
    case 'add-to-playlist':
      openAddToPlaylist(track)
      break
    case 'download':
      void handleTrackDownload(track)
      break
  }
}

onMounted(() => {
  void downloadStore.initEvents()
  void downloadStore.loadDownloads()
  void loadDetail()
})
</script>

<template>
  <div ref="viewRef" class="detail-view" @scroll="onTrackListScroll">
    <header class="detail-header" data-tauri-drag-region>
      <button class="back-btn" :title="t('common.back')" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
      <div class="header-search" v-if="!isLoading && tracks.length > 0">
        <span class="material-symbols-rounded search-icon">search</span>
        <input
          v-model="searchQuery"
          :placeholder="t('player.search_tracks')"
          class="search-input"
        />
      </div>
    </header>

    <!-- 加载状态：仅慢加载显示 spinner，短加载留空白避免闪现（UI-016） -->
    <div v-if="isLoading" class="state-center">
      <template v-if="isLoadingSlow">
        <span class="material-symbols-rounded spinning">progress_activity</span>
        <p>{{ t('player.loading') }}</p>
      </template>
    </div>

    <div v-else-if="isCloud && cloudLoginRequired" class="state-center">
      <span class="material-symbols-rounded" style="font-size: 48px; opacity: 0.3">cloud_off</span>
      <p>{{ t('library.netease_cloud_login_required') }}</p>
      <p class="cloud-hint">{{ t('library.netease_cloud_login_hint') }}</p>
    </div>

    <!-- 错误状态 -->
    <div v-else-if="error" class="state-center">
      <span class="material-symbols-rounded" style="font-size: 48px; opacity: 0.3">error</span>
      <p>{{ error }}</p>
      <button class="retry-btn" @click="loadDetail">{{ t('player.retry') }}</button>
    </div>

    <template v-else>
      <!-- 歌单 / 专辑 信息头 -->
      <div class="detail-hero">
        <div class="hero-cover">
          <BilibiliCoverImage v-if="heroCoverUrl" :src="heroCoverUrl">
            <span class="material-symbols-rounded filled" style="font-size: 48px; opacity: 0.3">{{ isCloud ? 'cloud' : 'queue_music' }}</span>
          </BilibiliCoverImage>
          <span v-else class="material-symbols-rounded filled" style="font-size: 48px; opacity: 0.3">{{ isCloud ? 'cloud' : 'queue_music' }}</span>
        </div>
        <div class="hero-info">
          <h1 class="hero-title">{{ playlistName }}</h1>
          <p v-if="creator" class="hero-creator">{{ creator }}</p>
          <p v-if="isCloud" class="hero-meta">{{ cloudSummary }}</p>
          <p v-else class="hero-meta">
            {{ t('player.track_count', { count: trackCount }) }} · {{ totalDuration }}
            <span v-if="playCount"> · {{ formatPlayCount(playCount) }}</span>
          </p>
          <ExpandableText v-if="description" class="hero-desc" :text="description" :lines="2" />
          <div class="hero-actions">
            <button class="play-all-btn" :disabled="!canPlayWholeList" @click="playAll">
              <span class="material-symbols-rounded filled">play_arrow</span>
              {{ t('player.play_all') }}
            </button>
            <button
              v-if="!isCloud"
              class="hero-icon-btn favorite-btn"
              :class="{ active: isFavoritePlaylist }"
              :disabled="favoriteBusy || !favoriteReady"
              :title="t(isFavoritePlaylist ? 'library.unfavorite_playlist' : 'library.favorite_playlist')"
              :aria-label="t(isFavoritePlaylist ? 'library.unfavorite_playlist' : 'library.favorite_playlist')"
              :aria-pressed="isFavoritePlaylist"
              @click="toggleFavorite"
            >
              <span class="material-symbols-rounded" :class="{ filled: isFavoritePlaylist }">favorite</span>
            </button>
            <button class="hero-icon-btn" :title="t('player.shuffle_play')" :disabled="!canPlayWholeList" @click="shufflePlay">
              <span class="material-symbols-rounded">shuffle</span>
            </button>
            <PlaylistSortButton v-if="!isAlbum" :sort="playlistSort" />
            <button
              v-if="isCloud"
              class="hero-icon-btn"
              :title="t('library.netease_cloud_refresh')"
              :aria-label="t('library.netease_cloud_refresh')"
              :disabled="cloudBusy"
              @click="loadDetail"
            >
              <span class="material-symbols-rounded">refresh</span>
            </button>
            <button class="hero-icon-btn" :title="t('common.multi_select')" @click="enterSelectionMode()">
              <span class="material-symbols-rounded">checklist</span>
            </button>
          </div>
        </div>
      </div>

      <div v-if="isCloud && cloudStatusText" class="cloud-status" role="status">
        <span class="material-symbols-rounded" :class="{ 'cloud-status-spin': cloudLoadingMore || cloudRefreshing }">
          {{ cloudLoadingMore || cloudRefreshing ? 'progress_activity' : 'info' }}
        </span>
        <span class="cloud-status-text">{{ cloudStatusText }}</span>
        <button v-if="!cloudBusy" class="retry-btn" @click="loadDetail">{{ t('player.retry') }}</button>
      </div>

      <!-- 歌曲列表 -->
      <div v-if="filteredTracks.length === 0" class="state-center">
        <template v-if="isCloud && !searchQuery.trim()">
          <p>{{ t('library.netease_cloud_empty') }}</p>
          <p class="cloud-hint">{{ t('library.netease_cloud_empty_hint') }}</p>
        </template>
        <p v-else>{{ searchQuery.trim() && tracks.length > 0 ? t('player.no_results') : t('player.empty_playlist') }}</p>
      </div>
      <div v-else>
        <TrackSelectionToolbar
          v-if="selectionMode"
          :selected-count="selectedTracks.length"
          :tracks="selectedTracks"
          :visible-selected-count="visibleSelectedCount"
          :all-visible-selected="allVisibleSelected"
          @select-all="toggleSelectAllVisible"
          @invert-selection="invertSelectionVisible"
          @play="playSelected"
          @play-next="playSelectedNext"
          @queue="queueSelected"
          @favorite="favoriteSelected"
          @playlist="openBatchAddToPlaylist"
          @download="downloadSelected"
          @exit="leaveSelectionMode"
        />
        <TrackListHeader album more :sort="playlistSort" />
        <div class="track-list">
        <div
          v-for="(track, index) in visibleTracks"
          :key="track.id"
          class="track-item"
          :class="{ active: player.currentTrack?.id === track.id, selected: selectionMode && selectedIds.has(track.id), 'selection-mode': selectionMode }"
          :data-track-key="track.id"
          @click="onTrackClick($event, () => playTrack(track), selectionMode)"
          @dblclick="onTrackDoubleClick($event, () => playTrack(track), selectionMode)"
          @pointerenter="player.prefetchIntent(track)"
          @focusin="player.prefetchIntent(track)"
          @contextmenu.prevent.stop="openTrackContextMenu($event, track)"
        >
          <button v-if="selectionMode" class="track-select" :title="t('download.select')" :aria-label="t('download.select')" :aria-pressed="selectedIds.has(track.id)" @click.stop="onTrackClick($event, () => toggleSelected(track.id), true)">
            <span class="material-symbols-rounded filled">{{ selectedIds.has(track.id) ? 'check_circle' : 'radio_button_unchecked' }}</span>
          </button>
          <div v-else class="track-index">
            <div v-if="player.currentTrack?.id === track.id && player.isPlaying" class="equalizer-bars"><span class="bar"/><span class="bar"/><span class="bar"/></div>
            <span v-else class="index-num">{{ index + 1 }}</span>
          </div>
          <div class="track-cover">
            <BilibiliCoverImage
              v-if="track.coverUrl || (props.isAlbum && coverUrl)"
              :src="track.coverUrl || coverUrl"
              loading="lazy"
            />
            <span v-else class="material-symbols-rounded filled">music_note</span>
          </div>
          <div class="track-info" role="button" tabindex="0" data-press>
            <div class="track-title">{{ track.title }}</div>
            <div class="track-meta">{{ track.artist }}<span v-if="track.album" class="track-meta-album"> · {{ track.album }}</span></div>
          </div>
          <div class="track-album">{{ track.album }}</div>
          <PlaylistSortDetail :sort="playlistSort" :track="track" album-shown />
          <div class="track-duration">{{ formatDuration(track.durationMs) }}</div>
          <button v-if="!selectionMode" class="track-more" :title="t('player.more_options')" :aria-label="t('player.more_options')" @click.stop="openTrackMenu($event, track)">
            <span class="material-symbols-rounded">more_vert</span>
          </button>
        </div>
        </div>
      </div>
    </template>

    <LocateTrackFab
      :visible="locateFabVisible"
      :label="t('player.locate_current')"
      @click="locateCurrentTrack"
    />

    <ModContextMenu
      :open="trackMenu.show"
      :x="trackMenu.x"
      :y="trackMenu.y"
      :items="trackMenuItems"
      :track="trackMenu.track"
      @update:open="trackMenu.show = $event"
      @click="handleTrackMenuClick"
    />

    <AddToPlaylistDialog v-model:open="showAddToPlaylist" :track="addToPlaylistTarget" :tracks="addToPlaylistTargets" :keep-added-at="addToPlaylistKeepsTimes" @added="finishSelection" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.play-all-btn:disabled { opacity: 0.45; cursor: default; filter: none; box-shadow: none; }

.cloud-hint {
  max-width: 360px;
  text-align: center;
  font-size: var(--fs-13);
  opacity: 0.8;
}

.cloud-status {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-bottom: 12px;
  padding: 10px 14px;
  border-radius: var(--radius-lg);
  background: var(--md-surface-container);
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);

  .material-symbols-rounded { font-size: 20px; }
  .cloud-status-text { flex: 1; min-width: 0; }
  .retry-btn { padding: 6px 16px; font-size: var(--fs-13); }
}

.cloud-status-spin { animation: spin 1s linear infinite; }

.track-more {
  width: 32px;
  height: 32px;
  border-radius: var(--radius-full);
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--md-on-surface-variant);
  opacity: 0;
  transition: opacity var(--duration-short), background var(--duration-short);

  .track-item:hover & { opacity: 0.6; }
  &:hover { opacity: 1 !important; background: var(--md-surface-container-high); }
  .material-symbols-rounded { font-size: 18px; }
}
</style>
