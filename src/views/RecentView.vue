<script setup lang="ts">
import { displayAlbum } from '@/modules/library/albumDisplay'
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import { ref, computed, watch } from 'vue'
import { useRouter } from 'vue-router'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { historyEntryKey, useHistoryStore } from '@/stores/history'
import { useDownloadStore } from '@/stores/download'
import { useI18n } from 'vue-i18n'
import AddToPlaylistDialog from '@/components/AddToPlaylistDialog.vue'
import TrackListHeader from '@/components/library/TrackListHeader.vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import ModContextMenu from '@/components/mods/app/ModContextMenu.vue'
import TrackSelectionToolbar from '@/components/TrackSelectionToolbar.vue'
import LocateTrackFab from '@/components/LocateTrackFab.vue'
import { useSelectionActions } from '@/composables/selection/useSelectionActions'
import { useTrackSelection } from '@/composables/useTrackSelection'
import { useLocateCurrentTrack } from '@/composables/useLocateCurrentTrack'
import { useTrackDownloadMenu } from '@/composables/useTrackDownloadMenu'
import { useDialogFocus } from '@/composables/useDialogFocus'
import { useEscapeClose } from '@/composables/useEscapeClose'
import {
  createContextMenuItem,
  type ContextMenuActionItem,
  type ContextMenuItem,
} from '@/utils/contextMenu'
import { formatTrackDuration as formatDuration } from '@/utils/timeFormat'

const router = useRouter()
const player = usePlayerStore()
const history = useHistoryStore()
const downloadStore = useDownloadStore()
const { t, locale } = useI18n()

const searchQuery = ref('')
const showClearConfirm = ref(false)
useEscapeClose(() => showClearConfirm.value, () => { showClearConfirm.value = false })
const clearDialogRef = ref<HTMLElement>()
const { keepTabInside } = useDialogFocus(() => showClearConfirm.value, clearDialogRef)
const trackMenu = ref<{ show: boolean; x: number; y: number; track: TrackInfo | null }>({
  show: false, x: 0, y: 0, track: null,
})
const showAddToPlaylist = ref(false)
const addToPlaylistTarget = ref<TrackInfo | null>(null)
const addToPlaylistTargets = ref<TrackInfo[]>([])

const filteredEntries = computed(() => filterAndRank(searchQuery.value, history.entries, entry =>
  trackSearchTokens({ ...entry.track, album: displayAlbum(entry.track.album) })))

const allHistoryTracks = computed(() => history.entries.map(entry => entry.track))
const visibleHistoryTracks = computed(() => filteredEntries.value.map(entry => entry.track))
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
} = useTrackSelection(allHistoryTracks, visibleHistoryTracks, historyEntryKey)
const { playSelectedNext, favoriteSelected, finishSelection } = useSelectionActions(selectedTracks, leaveSelectionMode)

// 历史不设上限：首屏只画一批，滚动接近底部再扩
const RENDER_CHUNK = 100
const renderCount = ref(RENDER_CHUNK)
const renderedEntries = computed(() => filteredEntries.value.slice(0, renderCount.value))
watch(renderedEntries, list => { void history.restoreBiliMetadata(list) }, { immediate: true })
let renderedQuery = searchQuery.value
watch(filteredEntries, (list) => {
  const queryChanged = searchQuery.value !== renderedQuery
  renderedQuery = searchQuery.value
  renderCount.value = queryChanged
    ? Math.min(RENDER_CHUNK, list.length)
    : Math.min(list.length, Math.max(renderCount.value, RENDER_CHUNK))
})

function onViewScroll(e: Event) {
  const el = e.currentTarget as HTMLElement | null
  if (!el || renderCount.value >= filteredEntries.value.length) return
  if (el.scrollTop + el.clientHeight >= el.scrollHeight - 2400) {
    renderCount.value = Math.min(filteredEntries.value.length, renderCount.value + RENDER_CHUNK)
  }
}

// 定位到当前播放
const viewRef = ref<HTMLElement | null>(null)
const currentHistoryKey = computed(() => player.currentTrack ? historyEntryKey(player.currentTrack) : null)
const currentRowKey = computed(() => {
  const key = currentHistoryKey.value
  if (!key) return null
  return filteredEntries.value.some(entry => historyEntryKey(entry.track) === key) ? key : null
})
const { fabVisible: locateFabVisible, locate: locateCurrentTrack } = useLocateCurrentTrack({
  containerRef: viewRef,
  currentKey: currentRowKey,
  suppressed: selectionMode,
  ensureRendered: key => {
    const index = filteredEntries.value.findIndex(entry => historyEntryKey(entry.track) === key)
    if (index < 0) return false
    if (index >= renderCount.value) renderCount.value = Math.min(filteredEntries.value.length, index + 20)
    return true
  },
})

function formatRelativeTime(timestamp: number): string {
  const diff = Date.now() - timestamp
  const minutes = Math.floor(diff / 60000)
  if (minutes < 1) return t('recent.just_now')
  if (minutes < 60) return t('recent.minutes_ago', { count: minutes })
  const hours = Math.floor(minutes / 60)
  if (hours < 24) return t('recent.hours_ago', { count: hours })
  const days = Math.floor(hours / 24)
  if (days < 7) return t('recent.days_ago', { count: days })
  return new Date(timestamp).toLocaleDateString(locale.value)
}

function playAll() {
  // 搜索只用来定位歌曲：点击后仍按完整列表排队，从这首开始播放，不把队列缩成搜索结果
  const tracks = history.entries.map(e => e.track)
  if (tracks.length === 0) return
  player.playAll(tracks)
}

function shufflePlay() {
  // 搜索只用来定位歌曲：点击后仍按完整列表排队，从这首开始播放，不把队列缩成搜索结果
  const tracks = history.entries.map(e => e.track)
  if (tracks.length === 0) return
  player.shufflePlay(tracks)
}

function playEntry(index: number) {
  const target = filteredEntries.value[index]?.track
  if (!target) return
  if (selectionMode.value) {
    toggleSelected(historyEntryKey(target))
    return
  }
  // 搜索只用来定位歌曲：点击后仍按完整列表排队，从这首开始播放，不把队列缩成搜索结果
  const tracks = history.entries.map(e => e.track)
  if (!target.playlistKey && tracks.some(track => track !== target && track.id === target.id)) {
    // 旧同步条目可能共用视频 ID，播放时沿用历史条目的分 P 身份区分队列行
    const keyedTracks = tracks.map(track => track.id === target.id && !track.playlistKey
      ? { ...track, playlistKey: historyEntryKey(track) }
      : track)
    player.playAll(keyedTracks, target.id, historyEntryKey(target))
    return
  }
  player.playAll(tracks, target.id, target.playlistKey)
}

function clearHistory() {
  history.clear()
  leaveSelectionMode()
  showClearConfirm.value = false
}

function openTrackMenu(e: MouseEvent, track: TrackInfo) {
  if (selectionMode.value) {
    toggleSelected(historyEntryKey(track))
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
    toggleSelected(historyEntryKey(track))
    return
  }
  trackMenu.value = { show: true, x: e.clientX, y: e.clientY, track }
}

function closeTrackMenu() {
  trackMenu.value.show = false
}

const { downloadMenuItem, downloadFromMenu } = useTrackDownloadMenu(() => trackMenu.value.track, closeTrackMenu)

function addToQueueNext(track: TrackInfo) {
  closeTrackMenu()
  player.addToQueueNext(track)
}

function addToQueueEnd(track: TrackInfo) {
  closeTrackMenu()
  player.addToQueueEnd(track)
}

function openAddToPlaylist(track: TrackInfo) {
  closeTrackMenu()
  addToPlaylistTarget.value = track
  addToPlaylistTargets.value = []
  showAddToPlaylist.value = true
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

const trackMenuItems = computed<ContextMenuItem[]>(() => [
  createContextMenuItem(t('common.multi_select'), { id: 'select', icon: 'checklist' }),
  createContextMenuItem(t('player.play_next'), { id: 'play-next', icon: 'queue_play_next' }),
  createContextMenuItem(t('player.add_to_queue'), { id: 'add-to-queue', icon: 'add_to_queue' }),
  createContextMenuItem(t('player.add_to_playlist'), { id: 'add-to-playlist', icon: 'playlist_add' }),
  downloadMenuItem.value,
])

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
      void downloadFromMenu()
      break
  }
}
</script>

<template>
  <div ref="viewRef" class="detail-view" @scroll.passive="onViewScroll">
    <header class="detail-header" data-tauri-drag-region>
      <button class="back-btn" :title="t('common.back')" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
      <h2 class="header-title">{{ t('home.recent_play') }}</h2>
      <div class="header-search" v-if="history.entries.length > 0">
        <span class="material-symbols-rounded search-icon">search</span>
        <input v-model="searchQuery" :placeholder="t('player.search_tracks')" class="search-input" />
      </div>
    </header>

    <div v-if="history.entries.length === 0" class="state-center">
      <span class="material-symbols-rounded" style="font-size: 48px; opacity: 0.2">history</span>
      <p>{{ t('recent.no_history') }}</p>
    </div>

    <template v-else>
      <div class="recent-actions">
        <button class="play-all-btn" @click="playAll">
          <span class="material-symbols-rounded filled">play_arrow</span>
          {{ t('player.play_all') }}
        </button>
        <button class="action-btn" :title="t('player.shuffle_play')" :aria-label="t('player.shuffle_play')" @click="shufflePlay">
          <span class="material-symbols-rounded">shuffle</span>
        </button>
        <button class="action-btn" :title="t('common.multi_select')" @click="enterSelectionMode()">
          <span class="material-symbols-rounded">checklist</span>
        </button>
        <div style="flex:1" />
        <button class="action-btn danger" :title="t('recent.clear_history')" :aria-label="t('recent.clear_history')" @click="showClearConfirm = true">
          <span class="material-symbols-rounded">delete_sweep</span>
        </button>
      </div>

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
      <div v-if="filteredEntries.length === 0" class="search-empty">{{ t('player.no_results') }}</div>
      <TrackListHeader album more :extra="t('library.column_played')" />
      <div class="track-list">
        <div
          v-for="(entry, index) in renderedEntries"
          :key="historyEntryKey(entry.track)"
          class="track-item"
          :class="{ active: currentHistoryKey === historyEntryKey(entry.track), selected: selectionMode && selectedIds.has(historyEntryKey(entry.track)), 'selection-mode': selectionMode }"
          :data-track-key="historyEntryKey(entry.track)"
          @click="playEntry(index)"
          @contextmenu.prevent.stop="openTrackContextMenu($event, entry.track)"
        >
          <button v-if="selectionMode" class="track-select" :title="t('download.select')" :aria-label="t('download.select')" :aria-pressed="selectedIds.has(historyEntryKey(entry.track))" @click.stop="toggleSelected(historyEntryKey(entry.track))">
            <span class="material-symbols-rounded filled">{{ selectedIds.has(historyEntryKey(entry.track)) ? 'check_circle' : 'radio_button_unchecked' }}</span>
          </button>
          <div v-else class="track-index">
            <div v-if="currentHistoryKey === historyEntryKey(entry.track) && player.isPlaying" class="equalizer-bars"><span class="bar"/><span class="bar"/><span class="bar"/></div>
            <span v-else class="index-num">{{ index + 1 }}</span>
          </div>
          <div class="track-cover">
            <BilibiliCoverImage v-if="entry.track.coverUrl" :src="entry.track.coverUrl" :thumbnail="[88, 88]" loading="lazy">
              <span class="material-symbols-rounded filled">music_note</span>
            </BilibiliCoverImage>
            <span v-else class="material-symbols-rounded filled">music_note</span>
          </div>
          <div class="track-info" role="button" tabindex="0" data-press>
            <div class="track-title">{{ entry.track.title || t('stats.unknown_track') }}</div>
            <div class="track-meta">{{ entry.track.artist }}<span v-if="displayAlbum(entry.track.album)" class="track-meta-album">{{ entry.track.artist ? ' · ' : '' }}{{ displayAlbum(entry.track.album) }}</span></div>
          </div>
          <div class="track-album">{{ displayAlbum(entry.track.album) }}</div>
          <div class="track-time-ago">{{ formatRelativeTime(entry.playedAt) }}</div>
          <div class="track-duration">{{ formatDuration(entry.track.durationMs) }}</div>
          <button v-if="!selectionMode" class="track-more" :title="t('player.more_options')" :aria-label="t('player.more_options')" @click.stop="openTrackMenu($event, entry.track)">
            <span class="material-symbols-rounded">more_vert</span>
          </button>
          <button v-if="!selectionMode" class="track-remove" :title="t('server.remove')" :aria-label="t('server.remove')" @click.stop="history.remove(historyEntryKey(entry.track))">
            <span class="material-symbols-rounded">close</span>
          </button>
        </div>
      </div>
    </template>

    <!-- 清空确认对话框 -->
    <Teleport to="body">
      <div v-if="showClearConfirm" class="dialog-overlay" @click="showClearConfirm = false">
        <div ref="clearDialogRef" class="dialog-card" role="dialog" aria-modal="true" :aria-label="t('recent.clear_history')" tabindex="-1" @click.stop @keydown.tab="keepTabInside">
          <h3>{{ t('recent.clear_history') }}</h3>
          <p>{{ t('recent.clear_confirm_msg') }}</p>
          <div class="dialog-actions">
            <button class="dialog-btn" @click="showClearConfirm = false">{{ t('common.cancel') }}</button>
            <button class="dialog-btn danger" @click="clearHistory">{{ t('recent.clear_confirm_btn') }}</button>
          </div>
        </div>
      </div>
    </Teleport>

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

.header-title {
  font-size: 18px;
  font-weight: 600;
  flex-shrink: 0;
}

.recent-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 16px;
}

.search-empty {
  padding: 40px 0;
  text-align: center;
  font-size: var(--fs-14);
  color: var(--md-on-surface-variant);
}

.action-btn {
  width: 40px;
  height: 40px;
  border-radius: var(--radius-full);
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--md-on-surface-variant);
  transition: background var(--duration-short);

  &:hover { background: var(--md-surface-container-high); }
  &.danger:hover { color: var(--md-error, #FFB4AB); }
  .material-symbols-rounded { font-size: 22px; }
}

.track-time-ago {
  font-size: var(--fs-11);
  color: var(--md-on-surface-variant);
  flex-shrink: 0;
  min-width: 60px;
  text-align: right;
}

.track-remove {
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

// 对话框
.dialog-overlay {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.5);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 500;
}

.dialog-card {
  background: var(--md-surface-container-high);
  border-radius: var(--radius-xl, 28px);
  padding: 24px;
  min-width: 300px;
  max-width: 400px;

  h3 { font-size: 18px; font-weight: 600; margin-bottom: 12px; }
  p { font-size: var(--fs-14); color: var(--md-on-surface-variant); line-height: 1.5; }
}

.dialog-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
  margin-top: 20px;
}

.dialog-btn {
  padding: 8px 20px;
  border-radius: var(--radius-full);
  font-size: var(--fs-14);
  font-weight: 500;
  transition: background var(--duration-short);

  &:hover { background: var(--md-surface-container-highest); }
  &.danger { color: var(--md-error, #FFB4AB); }
  &.danger:hover { background: color-mix(in srgb, var(--md-error, #FFB4AB) 12%, transparent); }
}
</style>
