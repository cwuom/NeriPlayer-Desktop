<script setup lang="ts">
import { useBiliVideoPartsStore } from '@/stores/biliVideoParts'
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import { ref, computed, onMounted, onUnmounted, watch } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { normalizeTrack, usePlayerStore, type TrackInfo } from '@/stores/player'
import { useDownloadStore } from '@/stores/download'
import { useShownPlaylist } from '@/stores/mods/app/lists'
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
  playlistDetailCacheKey,
  previewCachedDetail,
  replacePlaylistDetailCache,
} from '@/modules/library/playlistDetailCache'
import { recordPlaylistOpen } from '@/modules/library/playlistUsage'
import {
  biliOwnerId,
  cancelBiliDetailLoad,
  loadBiliFavoriteFolder,
  nextBiliDetailLoadId,
  nextFolderSnapshot,
  resolveBiliFavoriteFolderRefresh,
  reusableFolderSignature,
  type BiliFolderSnapshot,
} from '@/modules/bilibili/biliFavoriteFolder'
import { isBiliWatchLaterAccountChanged, loadBiliWatchLater } from '@/modules/bilibili/biliWatchLater'
import { usePlaylistFavorite } from '@/composables/usePlaylistFavorite'
import { dig } from '@/utils/json'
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
const folderName = ref('')
const coverUrl = ref('')
const mediaCount = ref(0)
const searchQuery = ref('')

const tracks = ref<TrackInfo[]>([])

interface BiliDetailCache extends BiliFolderSnapshot {
  folderName: string
  coverUrl: string
  mediaCount: number
  tracks: TrackInfo[]
}

function applyDetailCache(cache: BiliDetailCache) {
  folderName.value = cache.folderName
  coverUrl.value = cache.coverUrl
  mediaCount.value = cache.mediaCount
  tracks.value = cache.tracks
}

function saveDetailCache(cacheKey: string, snapshot: BiliFolderSnapshot = {}) {
  void replacePlaylistDetailCache<BiliDetailCache>(cacheKey, {
    folderName: folderName.value,
    coverUrl: coverUrl.value,
    mediaCount: mediaCount.value,
    tracks: tracks.value,
    ...snapshot,
  })
}

const playlistSort = usePlaylistSort(() => (route.name === 'bili-playlist'
  ? `bilibili:${String(route.query.kind || 'favorite')}:${String(route.params.mediaId)}`
  : null))
/** 模组整理过的样子。编号前面的种类和手机上一样 */
const shownTracks = playlistSort.apply(useShownPlaylist(() => ({
  source: 'bilibili', id: `${String(route.query.kind || 'favorite')}-${String(route.params.mediaId)}`, title: folderName.value,
}), () => tracks.value))
const filteredTracks = computed(() => filterAndRank(searchQuery.value, shownTracks.value, trackSearchTokens))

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
} = useTrackSelection(shownTracks, filteredTracks)
const { playSelectedNext, favoriteSelected, finishSelection } = useSelectionActions(selectedTracks, leaveSelectionMode)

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

// 路由切到另一个歌单（同一组件复用）或离开页面后，旧请求的结果一律丢弃
let loadGeneration = 0
// 收藏夹 / 稍后再看由后端整夹翻页：换页或离开时让后端停下还在翻页的那一轮
let detailLoadId = 0

function stopDetailLoad() {
  if (detailLoadId) cancelBiliDetailLoad(detailLoadId)
  detailLoadId = 0
}
const loadingMorePages = ref(false)
const partialLoadError = ref<string | null>(null)
// 翻页到安全上限仍有下一页时只拿到了前面一部分，不能当收藏快照
const detailCapped = ref(false)
// 收藏夹有分页或合集没拿到（多半是风控），列表不完整
const favoriteIncomplete = ref(false)

// 收藏歌单：收藏夹要等新鲜的文件夹信息给出归属 mid，才能区分自建 / 订阅（对齐 Android BiliPlaylistKind）
const folderOwner = ref<{ mid: string, fid: string, name: string } | null>(null)
const archiveKind = computed(() => (route.query.kind === 'collection' ? 'COLLECTION' : route.query.kind === 'series' ? 'SERIES' : null))
// 稍后再看绑定登录账号，和 Android 一样不能收藏成歌单
const isWatchLater = computed(() => route.query.kind === 'watch_later')
const favoriteReady = computed(() =>
  !error.value && !!folderName.value && !loadingMorePages.value && !partialLoadError.value && !detailCapped.value
  && !favoriteIncomplete.value && (archiveKind.value !== null || folderOwner.value !== null))
const {
  isFavorite: isFavoritePlaylist,
  busy: favoriteBusy,
  toggle: toggleFavorite,
  syncLoaded: syncFavorite,
} = usePlaylistFavorite(
  () => {
    if (!favoriteReady.value) return null
    const kind = archiveKind.value
    return {
      source: 'bili',
      id: String(route.params.mediaId),
      name: folderName.value,
      coverUrl: coverUrl.value,
      trackCount: mediaCount.value || tracks.value.length,
      ...(kind
        ? { biliKind: kind, mid: String(route.query.mid || ''), subtitle: String(route.query.uploader || '') || undefined }
        : { mid: folderOwner.value?.mid, fid: folderOwner.value?.fid, subtitle: folderOwner.value?.name || undefined }),
    }
  },
  () => tracks.value,
)

/** force：重试时不比对首页签名，强制重新翻页（对齐 Android retry 的 forceRefresh） */
async function loadDetail(force = false) {
  const request = ++loadGeneration
  stopDetailLoad()
  const mediaId = Number(route.params.mediaId)
  const archive = route.query.kind === 'collection' || route.query.kind === 'series' ? route.query.kind : null
  error.value = null
  partialLoadError.value = null
  loadingMorePages.value = false
  detailCapped.value = false
  favoriteIncomplete.value = false
  folderOwner.value = null
  if (!mediaId) {
    error.value = t('player.load_failed')
    isLoading.value = false
    return
  }
  if (archive) {
    await loadArchive(request, mediaId, archive)
    return
  }
  if (route.query.kind === 'watch_later') {
    await loadWatchLater(request, mediaId)
    return
  }

  const cacheKey = playlistDetailCacheKey('bilibili-favorite', mediaId)
  isLoading.value = true
  let cachedDetail = null as BiliDetailCache | null
  const cached = previewCachedDetail<BiliDetailCache>(cacheKey, (detail) => {
    if (request !== loadGeneration) return false
    applyDetailCache(detail)
    cachedDetail = detail
    isLoading.value = false
  })

  try {
    // 先拿到缓存里的首页签名再请求：第 1 页没变时后端不再翻页（对齐 Android loadFavoriteFolderVideos）
    await cached.shown()
    if (request !== loadGeneration) return
    detailLoadId = nextBiliDetailLoadId()
    const loaded = await loadBiliFavoriteFolder(
      mediaId,
      detailLoadId,
      () => request === loadGeneration,
      force ? undefined : reusableFolderSignature(cachedDetail),
    )
    if (!loaded) return
    cached.markFresh()
    const { info } = loaded
    folderName.value = String(info.title || '')
    coverUrl.value = String(info.cover || '')
    const refresh = resolveBiliFavoriteFolderRefresh(loaded, cachedDetail?.tracks ?? null)
    tracks.value = refresh.tracks
    // 合集展开后条数和 media_count 对不上，显示实际列表条数；被上限截断时列表不全，仍用接口计数
    mediaCount.value = loaded.capped ? Number(info.media_count) || tracks.value.length : tracks.value.length
    detailCapped.value = loaded.capped
    favoriteIncomplete.value = refresh.incomplete
    // 缓存不记完整性：缺页或被上限截断的列表写进去，下次预览会被当成完整列表拿去收藏
    if (refresh.writeCache) saveDetailCache(cacheKey, nextFolderSnapshot(loaded, cachedDetail))
    folderOwner.value = {
      mid: String(biliOwnerId(info.mid ?? dig(info, 'upper', 'mid')) ?? ''),
      fid: String(biliOwnerId(info.fid) ?? ''),
      name: String(dig(info, 'upper', 'name') || ''),
    }
    if (refresh.complete) syncFavorite()
    // 收藏夹归属（决定 CREATED/COLLECTED）只有新鲜的文件夹信息里有，缓存预览不记
    recordPlaylistOpen({
      source: 'bili',
      id: mediaId,
      mid: biliOwnerId(info.mid ?? dig(info, 'upper', 'mid')),
      fid: biliOwnerId(info.fid),
      name: folderName.value,
      coverUrl: coverUrl.value,
      trackCount: mediaCount.value || tracks.value.length,
    })
  } catch (e) {
    if (request === loadGeneration && !(await cached.shown())) {
      error.value = String(e ?? '') || t('player.load_failed')
    }
  } finally {
    if (request === loadGeneration) isLoading.value = false
  }
}

/** 稍后再看没有自己的封面，借列表第一个视频的封面（对齐 Android withLoadedContent） */
function showWatchLaterTracks(list: TrackInfo[]) {
  tracks.value = list
  mediaCount.value = list.length
  coverUrl.value = list[0]?.coverUrl ?? ''
}

// 稍后再看：mediaId 是入口所属账号的 mid，缓存按账号存；不记首页使用记录、不同步收藏
async function loadWatchLater(request: number, accountMid: number) {
  folderName.value = t('library.bili_watch_later')
  showWatchLaterTracks([])
  isLoading.value = true
  let showingCache = false
  try {
    detailLoadId = nextBiliDetailLoadId()
    const loaded = await loadBiliWatchLater(accountMid, detailLoadId, () => request === loadGeneration, (cached) => {
      showWatchLaterTracks(cached)
      showingCache = true
      isLoading.value = false
    })
    if (!loaded) return
    showWatchLaterTracks(loaded.tracks)
    favoriteIncomplete.value = loaded.incomplete
  } catch (e) {
    if (request !== loadGeneration) return
    if (isBiliWatchLaterAccountChanged(e)) {
      // 连同已展示的缓存和借来的封面一起清掉，磁盘缓存留给原账号
      showWatchLaterTracks([])
      error.value = t('player.bili_watch_later_account_changed')
    } else if (!showingCache) {
      error.value = String(e ?? '') || t('player.load_failed')
    }
  } finally {
    if (request === loadGeneration) isLoading.value = false
  }
}

interface ArchivePage {
  tracks: unknown[]
  page: number
  total: number
  hasMore: boolean
}

// 合集 / 视频列表：按 UP 主空间归档分页（每页 30），首页到了就先显示，其余页接着补
const ARCHIVE_MAX_PAGES = 100

async function loadArchive(request: number, contentId: number, kind: 'collection' | 'series') {
  const mid = Number(route.query.mid)
  const uploader = String(route.query.uploader || '')
  const name = String(route.query.name || '')
  folderName.value = name
  coverUrl.value = String(route.query.cover || '')
  mediaCount.value = Number(route.query.count) || 0
  if (!Number.isSafeInteger(mid) || mid <= 0) {
    error.value = t('player.load_failed')
    isLoading.value = false
    return
  }
  const cacheKey = playlistDetailCacheKey(`bilibili-${kind}`, contentId)
  isLoading.value = true
  // 缓存里是完整列表：新数据补齐之前继续显示它，不先缩成第一页再慢慢变长
  let showingCache = false
  const cached = previewCachedDetail<BiliDetailCache>(cacheKey, (detail) => {
    if (request !== loadGeneration) return false
    applyDetailCache(detail)
    showingCache = true
    isLoading.value = false
  })
  // 后端 TrackInfo 是 snake_case（cover_url、duration_ms），先规整成前端字段
  const toTrack = (raw: unknown): TrackInfo => {
    const track = normalizeTrack(raw)
    return { ...track, artist: track.artist || uploader, album: name }
  }
  const seen = new Set<string>()
  const collected: TrackInfo[] = []
  let hasMore = false
  try {
    for (let page = 1; page <= ARCHIVE_MAX_PAGES; page++) {
      const loaded = await invoke<ArchivePage>('get_bili_artist_collection', { mid, contentId, kind, page })
      if (request !== loadGeneration) return
      for (const track of loaded.tracks.map(toTrack)) {
        if (seen.has(track.id)) continue
        seen.add(track.id)
        collected.push(track)
      }
      if (page === 1) {
        cached.markFresh()
        mediaCount.value = loaded.total || mediaCount.value
        isLoading.value = false
      }
      if (!showingCache || !loaded.hasMore) tracks.value = [...collected]
      loadingMorePages.value = loaded.hasMore
      hasMore = loaded.hasMore
      if (!loaded.hasMore) break
    }
    loadingMorePages.value = false
    detailCapped.value = hasMore
    tracks.value = [...collected]
    if (!detailCapped.value) saveDetailCache(cacheKey)
    if (!detailCapped.value) syncFavorite()
    recordPlaylistOpen({
      source: 'bili',
      id: contentId,
      mid,
      subtype: kind === 'collection' ? 'COLLECTION' : 'SERIES',
      name: folderName.value,
      coverUrl: coverUrl.value,
      trackCount: mediaCount.value || tracks.value.length,
    })
  } catch (e) {
    if (request !== loadGeneration) return
    loadingMorePages.value = false
    const message = String(e ?? '') || t('player.load_failed')
    // 已经显示了一部分（前几页或缓存）时保留列表，只在列表下方提示没加载完
    if (collected.length > 0 || showingCache) partialLoadError.value = message
    else if (!(await cached.shown())) error.value = message
  } finally {
    if (request === loadGeneration) isLoading.value = false
  }
}

watch(() => [route.params.mediaId, route.query.kind, route.query.mid], () => {
  if (route.name === 'bili-playlist') void loadDetail()
})

onUnmounted(() => {
  loadGeneration++
  stopDetailLoad()
})

function playAll() {
  if (shownTracks.value.length === 0) return
  player.playAll(shownTracks.value)
}

function shufflePlay() {
  if (shownTracks.value.length === 0) return
  player.shufflePlay(shownTracks.value)
}

const biliParts = useBiliVideoPartsStore()

function playTrack(track: TrackInfo) {
  if (selectionMode.value) {
    toggleSelected(track.id)
    return
  }
  // 搜索只用来定位歌曲：点击后仍按完整列表排队，从这首开始播放，不把队列缩成搜索结果
  void biliParts.request(track, () => player.playAll(shownTracks.value, track.id))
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
            <span class="material-symbols-rounded filled" style="font-size: 48px; opacity: 0.3">video_library</span>
          </BilibiliCoverImage>
          <span v-else class="material-symbols-rounded filled" style="font-size: 48px; opacity: 0.3">video_library</span>
        </div>
        <div class="hero-info">
          <h1 class="hero-title">{{ folderName }}</h1>
          <p class="hero-meta">{{ t('player.video_count', { count: mediaCount }) }}</p>
          <div class="hero-actions">
            <button class="play-all-btn" @click="playAll">
              <span class="material-symbols-rounded filled">play_arrow</span>
              {{ t('player.play_all') }}
            </button>
            <button
              v-if="!isWatchLater"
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
            <div class="track-cover-wide">
              <BilibiliCoverImage v-if="track.coverUrl" :src="track.coverUrl" :thumbnail="[160, 100]" loading="lazy">
                <span class="material-symbols-rounded filled">movie</span>
              </BilibiliCoverImage>
              <span v-else class="material-symbols-rounded filled">movie</span>
            </div>
            <div class="track-info" role="button" tabindex="0" data-press>
              <div class="track-title">{{ track.title }}</div>
              <div class="track-meta">{{ track.artist }}</div>
            </div>
            <PlaylistSortDetail :sort="playlistSort" :track="track" />
            <div class="track-duration">{{ formatDuration(track.durationMs) }}</div>
            <button v-if="!selectionMode" class="track-more" :title="t('player.more_options')" :aria-label="t('player.more_options')" @click.stop="openTrackMenu($event, track)">
              <span class="material-symbols-rounded">more_vert</span>
            </button>
          </div>
        </div>
        <div v-if="loadingMorePages" class="list-footer">
          <span class="material-symbols-rounded spinning">progress_activity</span>
          <span>{{ t('player.loading') }}</span>
        </div>
        <div v-else-if="partialLoadError" class="list-footer">
          <span>{{ t('player.playlist_partial_load_failed', { error: partialLoadError }) }}</span>
          <button class="retry-btn" @click="loadDetail(true)">{{ t('player.retry') }}</button>
        </div>
      </div>
      <!-- 放在列表外：收藏的合集全部没加载出来时列表为空，也要能看到提示 -->
      <div v-if="favoriteIncomplete" class="list-footer">
        <span>{{ t('player.bili_favorites_incomplete') }}</span>
        <button class="retry-btn" @click="loadDetail(true)">{{ t('player.retry') }}</button>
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

.list-footer {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 16px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
}
</style>
