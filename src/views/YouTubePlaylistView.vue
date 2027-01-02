<script setup lang="ts">
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import { ref, computed, onMounted } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { useDownloadStore } from '@/stores/download'
import { useShownPlaylist } from '@/stores/mods/app/lists'
import { useSettingsStore } from '@/stores/settings'
import { useAuthStore } from '@/stores/auth'
import { useDelayedFlag } from '@/composables/useDelayedFlag'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import AddToPlaylistDialog from '@/components/AddToPlaylistDialog.vue'
import PlaylistSortButton from '@/components/library/PlaylistSortButton.vue'
import PlaylistSortDetail from '@/components/library/PlaylistSortDetail.vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import ModContextMenu from '@/components/mods/app/ModContextMenu.vue'
import TrackSelectionToolbar from '@/components/TrackSelectionToolbar.vue'
import LocateTrackFab from '@/components/LocateTrackFab.vue'
import { useSelectionActions } from '@/composables/selection/useSelectionActions'
import { usePlaylistSort } from '@/composables/library/usePlaylistSort'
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
  readPlaylistDetailCache,
  replacePlaylistDetailCache,
  writePlaylistDetailCache,
} from '@/modules/library/playlistDetailCache'
import { recordPlaylistOpen, youtubePlaylistIdFromBrowseId } from '@/modules/library/playlistUsage'
import { usePlaylistFavorite } from '@/composables/usePlaylistFavorite'
import {
  isYouTubePlaylistConfirmedEmpty,
  isYouTubePlaylistIncomplete,
  parseYouTubePlaylistDetailTracks,
  parseYouTubePlaylistMeta,
} from '@/modules/youtube/youtubePlaylistParse'
import { savedYouTubeCatalogKey, visibleYouTubeTracks, type YouTubeContentLabel } from '@/modules/youtube/youtubeContent'
import {
  loadYouTubePlaylist,
  youtubePlaylistCacheKey,
  youtubePlaylistCacheValue,
  type YouTubePlaylistCacheValue,
  type YouTubePlaylistRemoteDetail,
} from '@/modules/youtube/youtubePlaylistLoad'
import { formatTrackDuration as formatDuration } from '@/utils/timeFormat'

const route = useRoute()
const router = useRouter()
const player = usePlayerStore()
const { onTrackClick, onTrackDoubleClick } = useTrackActivation()
const downloadStore = useDownloadStore()
const settings = useSettingsStore()
const auth = useAuthStore()
const { t } = useI18n()

const isLoading = ref(true)
// 首次加载与手动刷新共用一次流程，进行中不再重入
const loadingDetail = ref(false)
// 慢加载才显示 spinner，避免快速加载时一闪而过（UI-016）
const isLoadingSlow = useDelayedFlag(isLoading)
const error = ref<string | null>(null)
const playlistName = ref('')
const subtitle = ref('')
const coverUrl = ref('')
const searchQuery = ref('')

// 全量曲目用于缓存和收藏，列表只显示内容偏好允许的那部分（对齐 Android forDisplay）
const loadedTracks = ref<TrackInfo[]>([])
const contentLabels = ref<Record<string, YouTubeContentLabel>>({})
const allowedTracks = computed(() => visibleYouTubeTracks(loadedTracks.value, contentLabels.value, settings))
const playlistSort = usePlaylistSort(`youtube:${String(route.params.browseId || '')}`)
/** 模组整理过的样子，没有模组要整理时就是原来那一份 */
const tracks = playlistSort.apply(useShownPlaylist(
  () => ({ source: 'youtube', id: String(route.params.browseId || ''), title: playlistName.value }), () => allowedTracks.value,
))

function applyDetailCache(cache: YouTubePlaylistCacheValue) {
  playlistName.value = cache.playlistName
  subtitle.value = cache.subtitle
  coverUrl.value = cache.coverUrl
  loadedTracks.value = cache.tracks
  contentLabels.value = cache.contentLabels ?? {}
  // 缓存只在完整加载后写入
  detailIncomplete.value = false
  isLoading.value = false
}

// 收藏歌单（对齐 Android：完整加载后才能收藏，曲目快照一起存下）
// 后端分页中断时只拿到前几页，这种结果不能当收藏快照；缓存只在完整加载时写入，可视为完整
const detailIncomplete = ref(false)
const filteredEmpty = computed(() => !detailIncomplete.value && loadedTracks.value.length > 0 && allowedTracks.value.length === 0)
const favoriteReady = computed(() => !error.value && !detailIncomplete.value && !!playlistName.value)
const {
  isFavorite: isFavoritePlaylist,
  busy: favoriteBusy,
  toggle: toggleFavorite,
  syncLoaded: syncFavorite,
} = usePlaylistFavorite(
  () => {
    const browseId = String(route.params.browseId || '')
    if (!favoriteReady.value || !browseId) return null
    return {
      source: 'youtubeMusic',
      browseId,
      playlistId: youtubePlaylistIdFromBrowseId(browseId),
      name: playlistName.value,
      coverUrl: coverUrl.value,
      trackCount: loadedTracks.value.length,
      subtitle: subtitle.value || undefined,
    }
  },
  () => loadedTracks.value,
)

const filteredTracks = computed(() => filterAndRank(searchQuery.value, tracks.value, trackSearchTokens))

// 大列表分块渲染（WebKitGTK 上千行一次性渲染会卡顿）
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
} = useTrackSelection(tracks, filteredTracks)
const { playSelectedNext, favoriteSelected, finishSelection } = useSelectionActions(selectedTracks, leaveSelectionMode)

// 正在播放的行优先用 player store 回传的真实时长（列表数据可能缺时长）
function displayDurationMs(track: TrackInfo): number {
  if (player.currentTrack?.id === track.id && player.durationMs > 0) return player.durationMs
  return track.durationMs
}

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
  ensureRendered: key => ensureTrackIndex(filteredTracks.value.findIndex(item => item.id === key)),
})

function applyPlaylistMeta(meta: ReturnType<typeof parseYouTubePlaylistMeta>) {
  if (meta.playlistName) playlistName.value = meta.playlistName
  if (meta.subtitle) subtitle.value = meta.subtitle
  if (meta.coverUrl) coverUrl.value = meta.coverUrl
}

async function fetchRemoteDetail(browseId: string, maxPages?: number): Promise<YouTubePlaylistRemoteDetail> {
  const data = await invoke<unknown>('get_youtube_playlist_detail', { browseId, maxPages })
  const meta = parseYouTubePlaylistMeta(data)
  return {
    ...meta,
    ...parseYouTubePlaylistDetailTracks(data, { browseId }),
    incomplete: isYouTubePlaylistIncomplete(data),
    confirmedEmpty: isYouTubePlaylistConfirmedEmpty(data),
  }
}

// 换了内容语言或地区就是另一份目录（对齐 Android catalogKey）；过滤只在展示时做，不进缓存键。
// 目录以后端已保存的偏好为准，与这次请求实际用的一致
function playlistCacheKey(browseId: string) {
  return youtubePlaylistCacheKey(browseId, savedYouTubeCatalogKey(settings.savedSnapshot), auth.youtube)
}

function applyRemoteDetail(detail: YouTubePlaylistRemoteDetail, browseId: string, cacheKey: string | null, playlistId: string) {
  detailIncomplete.value = detail.incomplete
  applyPlaylistMeta(detail)
  loadedTracks.value = detail.tracks
  contentLabels.value = detail.contentLabels
  // header 封面偶发缺失时用首曲封面兜底, 避免大图占位空白
  if (!coverUrl.value) {
    const firstCover = detail.tracks.find(t => !!t.coverUrl)?.coverUrl || ''
    if (firstCover) coverUrl.value = firstCover
  }
  isLoading.value = false
  if (detail.incomplete) return
  // 请求期间偏好存下了新值或换了号：这份结果不一定属于原来的键，不写缓存
  const writable = !!cacheKey && cacheKey === playlistCacheKey(browseId)
  if (detail.tracks.length === 0) {
    if (!detail.confirmedEmpty) return
    // 歌单确实清空了：删掉旧缓存免得重开时恢复已删除的曲目，收藏快照也一并同步成空
    if (writable) void replacePlaylistDetailCache(cacheKey, { tracks: [] })
  } else if (writable) {
    writePlaylistDetailCache<YouTubePlaylistCacheValue>(cacheKey, youtubePlaylistCacheValue({
      playlistName: playlistName.value,
      subtitle: subtitle.value,
      coverUrl: coverUrl.value,
      tracks: detail.tracks,
      contentLabels: detail.contentLabels,
    }, playlistId, Date.now()))
  }
  // 离场动画期间旧页面还活着，route 已指向新歌单：只在仍停留在本歌单时刷新收藏
  if (route.params.browseId === browseId) syncFavorite()
}

async function loadDetail(forceRefresh = false) {
  const browseId = route.params.browseId as string
  if (!browseId || loadingDetail.value) return

  const cacheKey = playlistCacheKey(browseId)
  const playlistId = youtubePlaylistIdFromBrowseId(browseId) ?? browseId
  const hasContent = loadedTracks.value.length > 0
  loadingDetail.value = true
  isLoading.value = !hasContent
  error.value = null
  try {
    const { outcome, error: failure } = await loadYouTubePlaylist({
      readCache: async () => cacheKey ? readPlaylistDetailCache<YouTubePlaylistCacheValue>(cacheKey) : null,
      fetchDetail: maxPages => fetchRemoteDetail(browseId, maxPages),
      showCache: applyDetailCache,
      showRemote: detail => applyRemoteDetail(detail, browseId, cacheKey, playlistId),
    }, { playlistId, forceRefresh })
    if (outcome === 'failed' && !hasContent) error.value = String(failure ?? '') || t('player.load_failed')
    else if (outcome !== 'failed') recordOpen(browseId)
  } finally {
    isLoading.value = false
    loadingDetail.value = false
  }
}

function recordOpen(browseId: string) {
  recordPlaylistOpen({
    source: 'youtubeMusic',
    browseId,
    playlistId: youtubePlaylistIdFromBrowseId(browseId),
    name: playlistName.value,
    subtitle: subtitle.value,
    coverUrl: coverUrl.value,
    trackCount: loadedTracks.value.length,
  })
}

function playAll() {
  if (tracks.value.length === 0) return
  player.playAll(tracks.value)
}

function shufflePlay() {
  if (tracks.value.length === 0) return
  player.shufflePlay(tracks.value)
}

function playTrack(track: TrackInfo) {
  if (selectionMode.value) {
    toggleSelected(track.id)
    return
  }
  // 搜索只用来定位歌曲：点击后仍按完整列表排队，从这首开始播放，不把队列缩成搜索结果
  player.playAll(tracks.value, track.id)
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

const trackMenu = ref<{ show: boolean; x: number; y: number; track: TrackInfo | null }>({
  show: false, x: 0, y: 0, track: null,
})
const showAddToPlaylist = ref(false)
const addToPlaylistTarget = ref<TrackInfo | null>(null)
const addToPlaylistTargets = ref<TrackInfo[]>([])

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
  trackMenu.value = { show: true, x: e.clientX, y: e.clientY, track }
}

function closeTrackMenu() {
  trackMenu.value.show = false
}

function openAddToPlaylist(track: TrackInfo) {
  closeTrackMenu()
  addToPlaylistTarget.value = track
  addToPlaylistTargets.value = []
  showAddToPlaylist.value = true
}

function openBatchAddToPlaylist() {
  if (selectedTracks.value.length === 0) return
  addToPlaylistTarget.value = null
  addToPlaylistTargets.value = [...selectedTracks.value]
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
        <input v-model="searchQuery" :placeholder="t('player.search_tracks')" class="search-input" />
      </div>
    </header>

    <div v-if="isLoading" class="state-center">
      <template v-if="isLoadingSlow">
        <span class="material-symbols-rounded spinning">progress_activity</span>
        <p>{{ t('player.loading') }}</p>
      </template>
    </div>

    <div v-else-if="error" class="state-center">
      <span class="material-symbols-rounded" style="font-size: 48px; opacity: 0.3">error</span>
      <p>{{ error }}</p>
      <button class="retry-btn" @click="loadDetail(true)">{{ t('player.retry') }}</button>
    </div>

    <template v-else>
      <div class="detail-hero">
        <div class="hero-cover">
          <BilibiliCoverImage v-if="coverUrl" :src="coverUrl">
            <span class="material-symbols-rounded filled" style="font-size: 48px; opacity: 0.3">queue_music</span>
          </BilibiliCoverImage>
          <span v-else class="material-symbols-rounded filled" style="font-size: 48px; opacity: 0.3">queue_music</span>
        </div>
        <div class="hero-info">
          <h1 class="hero-title">{{ playlistName }}</h1>
          <p v-if="subtitle" class="hero-creator">{{ subtitle }}</p>
          <p class="hero-meta">{{ t('player.track_count', { count: tracks.length }) }}</p>
          <div class="hero-actions">
            <button class="play-all-btn" @click="playAll">
              <span class="material-symbols-rounded filled">play_arrow</span>
              {{ t('player.play_all') }}
            </button>
            <button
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
            <button class="hero-icon-btn" :title="t('player.shuffle_play')" @click="shufflePlay">
              <span class="material-symbols-rounded">shuffle</span>
            </button>
            <PlaylistSortButton :sort="playlistSort" />
            <button class="hero-icon-btn" :title="t('common.multi_select')" @click="enterSelectionMode()">
              <span class="material-symbols-rounded">checklist</span>
            </button>
            <button
              class="hero-icon-btn"
              :title="t('player.refresh_playlist')"
              :aria-label="t('player.refresh_playlist')"
              :disabled="loadingDetail"
              @click="loadDetail(true)"
            >
              <span class="material-symbols-rounded" :class="{ spinning: loadingDetail }">refresh</span>
            </button>
          </div>
        </div>
      </div>

      <div v-if="filteredTracks.length === 0" class="state-center">
        <p v-if="filteredEmpty">{{ t('player.youtube_tracks_filtered') }}</p>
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
              <BilibiliCoverImage v-if="track.coverUrl" :src="track.coverUrl" loading="lazy">
                <span class="material-symbols-rounded filled">music_note</span>
              </BilibiliCoverImage>
              <span v-else class="material-symbols-rounded filled">music_note</span>
            </div>
            <div class="track-info" role="button" tabindex="0" data-press>
              <div class="track-title">{{ track.title }}</div>
              <div class="track-meta">{{ track.artist }}</div>
            </div>
            <PlaylistSortDetail :sort="playlistSort" :track="track" />
            <div class="track-duration">{{ formatDuration(displayDurationMs(track)) }}</div>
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

    <AddToPlaylistDialog v-model:open="showAddToPlaylist" :track="addToPlaylistTarget" :tracks="addToPlaylistTargets" @added="finishSelection" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;
</style>
