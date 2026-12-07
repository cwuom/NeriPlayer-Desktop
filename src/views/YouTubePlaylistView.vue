<script setup lang="ts">
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import { ref, computed, onMounted } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { useDownloadStore } from '@/stores/download'
import { useDelayedFlag } from '@/composables/useDelayedFlag'
import { useI18n } from 'vue-i18n'
import { invoke } from '@tauri-apps/api/core'
import AddToPlaylistDialog from '@/components/AddToPlaylistDialog.vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import TrackSelectionToolbar from '@/components/TrackSelectionToolbar.vue'
import LocateTrackFab from '@/components/LocateTrackFab.vue'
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
  playlistDetailCacheKey,
  previewCachedDetail,
  shouldKeepCachedDetail,
  writePlaylistDetailCache,
} from '@/modules/library/playlistDetailCache'
import { recordPlaylistOpen, youtubePlaylistIdFromBrowseId } from '@/modules/library/playlistUsage'
import { usePlaylistFavorite } from '@/composables/usePlaylistFavorite'
import {
  isYouTubePlaylistIncomplete,
  parseYouTubePlaylistTracks,
  parseYouTubePlaylistMeta,
} from '@/modules/youtube/youtubePlaylistParse'
import { formatTrackDuration as formatDuration } from '@/utils/timeFormat'

const route = useRoute()
const router = useRouter()
const player = usePlayerStore()
const { onTrackClick, onTrackDoubleClick } = useTrackActivation()
const downloadStore = useDownloadStore()
const { t } = useI18n()

const isLoading = ref(true)
// 慢加载才显示 spinner，避免快速加载时一闪而过（UI-016）
const isLoadingSlow = useDelayedFlag(isLoading)
const error = ref<string | null>(null)
const playlistName = ref('')
const subtitle = ref('')
const coverUrl = ref('')
const searchQuery = ref('')

const tracks = ref<TrackInfo[]>([])

interface YouTubeDetailCache {
  playlistName: string
  subtitle: string
  coverUrl: string
  tracks: TrackInfo[]
}

function applyDetailCache(cache: YouTubeDetailCache) {
  playlistName.value = cache.playlistName
  subtitle.value = cache.subtitle
  coverUrl.value = cache.coverUrl
  tracks.value = cache.tracks
}

function saveDetailCache(cacheKey: string) {
  writePlaylistDetailCache<YouTubeDetailCache>(cacheKey, {
    playlistName: playlistName.value,
    subtitle: subtitle.value,
    coverUrl: coverUrl.value,
    tracks: tracks.value,
  })
}

// 收藏歌单（对齐 Android：完整加载后才能收藏，曲目快照一起存下）
// 后端分页中断时只拿到前几页，这种结果不能当收藏快照；缓存只在完整加载时写入，可视为完整
const detailIncomplete = ref(false)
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
      trackCount: tracks.value.length,
      subtitle: subtitle.value || undefined,
    }
  },
  () => tracks.value,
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

async function loadDetail() {
  const browseId = route.params.browseId as string
  if (!browseId) return

  // v3：时长解析修复后必须废弃旧缓存，否则 durationMs=0 的旧详情会一直钉死列表
  const cacheKey = playlistDetailCacheKey('youtube-playlist-v3', browseId)
  isLoading.value = true
  error.value = null
  detailIncomplete.value = false
  const cached = previewCachedDetail<YouTubeDetailCache>(cacheKey, (detail) => {
    applyDetailCache(detail)
    isLoading.value = false
  })

  try {
    const data = await invoke<unknown>('get_youtube_playlist_detail', { browseId })
    const incomplete = isYouTubePlaylistIncomplete(data)
    // 元数据和曲目先暂存：等待缓存期间晚到的缓存会改写标题封面，决定采用网络结果后再一起写入
    const freshMeta = parseYouTubePlaylistMeta(data)
    const freshTracks = parseYouTubePlaylistTracks(data, { browseId })
    if (await shouldKeepCachedDetail(cached, incomplete, () => tracks.value.length, freshTracks.length)) {
      recordOpen(browseId)
      return
    }
    cached.markFresh()
    detailIncomplete.value = incomplete
    applyPlaylistMeta(freshMeta)
    tracks.value = freshTracks
    // header 封面偶发缺失时用首曲封面兜底, 避免大图占位空白
    if (!coverUrl.value) {
      const firstCover = tracks.value.find(t => !!t.coverUrl)?.coverUrl || ''
      if (firstCover) coverUrl.value = firstCover
    }
    if (!incomplete) saveDetailCache(cacheKey)
    recordOpen(browseId)
    // 离场动画期间旧页面还活着，route 已指向新歌单：只在仍停留在本歌单时刷新收藏
    if (!incomplete && route.params.browseId === browseId) syncFavorite()
  } catch (e) {
    if (await cached.shown()) recordOpen(browseId)
    else error.value = String(e ?? '') || t('player.load_failed')
  } finally {
    isLoading.value = false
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
    trackCount: tracks.value.length,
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
  const targets = [...selectedTracks.value]
  leaveSelectionMode()
  addToPlaylistTarget.value = null
  addToPlaylistTargets.value = targets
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
  downloadStore.initEvents()
  void downloadStore.loadDownloads()
  void loadDetail()
})
</script>

<template>
  <div ref="viewRef" class="detail-view" @scroll="onTrackListScroll">
    <header class="detail-header" data-tauri-drag-region>
      <button class="back-btn" @click="router.back()">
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
      <button class="retry-btn" @click="loadDetail">{{ t('player.retry') }}</button>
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
            <button class="hero-icon-btn" :title="t('common.multi_select')" @click="enterSelectionMode()">
              <span class="material-symbols-rounded">checklist</span>
            </button>
          </div>
        </div>
      </div>

      <div v-if="filteredTracks.length === 0" class="state-center">
        <p>{{ searchQuery.trim() && tracks.length > 0 ? t('player.no_results') : t('player.empty_playlist') }}</p>
      </div>
      <div v-else>
        <TrackSelectionToolbar
          v-if="selectionMode"
          :selected-count="selectedTracks.length"
          :visible-selected-count="visibleSelectedCount"
          :all-visible-selected="allVisibleSelected"
          @select-all="toggleSelectAllVisible"
          @invert-selection="invertSelectionVisible"
          @play="playSelected"
          @queue="queueSelected"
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
            <button v-if="selectionMode" class="track-select" @click.stop="onTrackClick($event, () => toggleSelected(track.id), true)">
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
            <div class="track-info">
              <div class="track-title">{{ track.title }}</div>
              <div class="track-meta">{{ track.artist }}</div>
            </div>
            <div class="track-duration">{{ formatDuration(displayDurationMs(track)) }}</div>
            <button v-if="!selectionMode" class="track-more" @click.stop="openTrackMenu($event, track)">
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

    <ContextMenu
      :open="trackMenu.show"
      :x="trackMenu.x"
      :y="trackMenu.y"
      :items="trackMenuItems"
      @update:open="trackMenu.show = $event"
      @click="handleTrackMenuClick"
    />

    <AddToPlaylistDialog v-model:open="showAddToPlaylist" :track="addToPlaylistTarget" :tracks="addToPlaylistTargets" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;
</style>
