<script setup lang="ts">
// 服务器和模组音源的歌曲列表：音乐库、探索页、专辑和歌单详情共用，行内操作与其它平台的歌单一致
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import AddToPlaylistDialog from '@/components/AddToPlaylistDialog.vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import TrackContextMenu from '@/components/TrackContextMenu.vue'
import TrackSelectionToolbar from '@/components/TrackSelectionToolbar.vue'
import PlaylistSortDetail from '@/components/library/PlaylistSortDetail.vue'
import TrackListHeader from '@/components/library/TrackListHeader.vue'
import ModBadges from '@/components/mods/source/ModBadges.vue'
import type { PlaylistSort } from '@/composables/library/usePlaylistSort'
import { useTrackActivation } from '@/composables/useTrackActivation'
import { useSelectionActions } from '@/composables/selection/useSelectionActions'
import { useTrackSelection } from '@/composables/useTrackSelection'
import { disabledReason, playableSongs, playOrExplain } from '@/modules/mods/source/playable'
import { useDownloadStore } from '@/stores/download'
import { usePlayerStore, type TrackInfo } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import { createContextMenuItem } from '@/utils/contextMenu'
import { formatTrackDuration as formatDuration } from '@/utils/timeFormat'
import { useRenderWindow } from './useRenderWindow'

const props = defineProps<{
  tracks: TrackInfo[]
  /** 播放时排进队列的完整列表；详情页里搜索只用来定位，不把队列缩成搜索结果 */
  queue?: TrackInfo[]
  /** 换成另一份列表时改变；同一份列表刷新时保持不变 */
  resetKey?: string
  /** 隐藏专辑列（专辑详情里每行都一样） */
  hideAlbum?: boolean
  /** 歌单的排序，用来在每行标出排序依据 */
  sort?: PlaylistSort
  /** 能把歌移出这个歌单，点了以后发出 remove */
  removable?: boolean
}>()
const emit = defineEmits<{ remove: [tracks: TrackInfo[]] }>()

const { t } = useI18n()
const player = usePlayerStore()
const downloads = useDownloadStore()
const { onTrackClick, onTrackDoubleClick } = useTrackActivation()

const all = computed(() => props.tracks)
const queue = computed(() => props.queue ?? props.tracks)
const { visibleItems, hasMore, sentinel, ensureIndex } = useRenderWindow(() => props.tracks, () => props.resetKey)
const {
  selectionMode, selectedIds, selectedItems, visibleSelectedCount, allVisibleSelected,
  enterSelectionMode, leaveSelectionMode, toggleSelected, toggleSelectAllVisible, invertSelectionVisible, pruneSelection,
} = useTrackSelection(queue, all)
const { playSelectedNext, favoriteSelected, finishSelection } = useSelectionActions(selectedItems, leaveSelectionMode)

watch(() => props.resetKey, leaveSelectionMode)
watch(queue, () => { if (selectionMode.value) pruneSelection() })

const menuRef = ref<InstanceType<typeof TrackContextMenu> | null>(null)
const playlistDialogOpen = ref(false)
const playlistTracks = ref<TrackInfo[]>([])

function play(track: TrackInfo) {
  if (selectionMode.value) return toggleSelected(track.id)
  playOrExplain(queue.value, track, reason => useToastStore().show(reason, 'info'), player.playAll)
}

const removeItem = () => (props.removable ? [createContextMenuItem(t('mods.removal_confirm'), { id: 'remove', icon: 'playlist_remove' })] : [])

/** 用户确认以后才移出，选好的歌先留着，取消了还能接着选 */
const removeSelected = () => emit('remove', [...selectedItems.value])

function openMenu(event: MouseEvent, track: TrackInfo) {
  if (selectionMode.value) {
    event.preventDefault()
    toggleSelected(track.id)
  } else menuRef.value?.open(event, track)
}

function takeSelected(): TrackInfo[] {
  const tracks = [...selectedItems.value]
  leaveSelectionMode()
  return tracks
}

function playSelected() {
  const tracks = playableSongs(takeSelected())
  if (tracks.length) player.playAll(tracks)
}

function queueSelected() {
  for (const track of takeSelected()) player.addToQueueEnd(track)
}

function addSelectedToPlaylist() {
  playlistTracks.value = [...selectedItems.value]
  playlistDialogOpen.value = playlistTracks.value.length > 0
}

function downloadSelected() {
  for (const track of takeSelected()) void downloads.downloadTrack(track)
}

/** 确保这首歌的行已经渲染，供「定位到当前播放」使用 */
function ensureRendered(trackId: string): boolean {
  return ensureIndex(props.tracks.findIndex(track => track.id === trackId))
}

defineExpose({ enterSelectionMode: () => enterSelectionMode(), leaveSelectionMode, selectionMode, ensureRendered })
</script>

<template>
  <div class="server-songs">
    <TrackSelectionToolbar
      v-if="selectionMode"
      class="server-selection"
      :selected-count="selectedItems.length"
      :tracks="selectedItems"
      :visible-selected-count="visibleSelectedCount"
      :all-visible-selected="allVisibleSelected"
      @select-all="toggleSelectAllVisible"
      @invert-selection="invertSelectionVisible"
      @play="playSelected"
      @play-next="playSelectedNext"
      @queue="queueSelected"
      @favorite="favoriteSelected"
      @playlist="addSelectedToPlaylist"
      @download="downloadSelected"
      :show-delete="removable"
      :delete-label="t('mods.removal_confirm')"
      @delete="removeSelected"
      @exit="leaveSelectionMode"
    />
    <TrackListHeader :album="!hideAlbum" more :sort="sort" />
    <div class="track-list">
      <div
        v-for="(track, index) in visibleItems"
        :key="track.id"
        class="track-item"
        :class="{ active: player.currentTrack?.id === track.id, selected: selectionMode && selectedIds.has(track.id), 'selection-mode': selectionMode, disabled: disabledReason(track) }"
        :data-track-key="track.id"
        role="button"
        tabindex="0"
        @click="onTrackClick($event, () => play(track), selectionMode)"
        @dblclick="onTrackDoubleClick($event, () => play(track), selectionMode)"
        @keydown.enter.self="play(track)"
        @pointerenter="player.prefetchIntent(track)"
        @focusin="player.prefetchIntent(track)"
        @contextmenu="openMenu($event, track)"
      >
        <span v-if="selectionMode" class="track-select" aria-hidden="true">
          <span class="material-symbols-rounded filled">{{ selectedIds.has(track.id) ? 'check_circle' : 'radio_button_unchecked' }}</span>
        </span>
        <div v-else class="track-index">
          <div v-if="player.currentTrack?.id === track.id && player.isPlaying" class="equalizer-bars">
            <span class="bar" /><span class="bar" /><span class="bar" />
          </div>
          <span v-else class="index-num">{{ index + 1 }}</span>
        </div>
        <div class="track-cover">
          <BilibiliCoverImage v-if="track.coverUrl" :src="track.coverUrl" loading="lazy">
            <span class="material-symbols-rounded filled">music_note</span>
          </BilibiliCoverImage>
          <span v-else class="material-symbols-rounded filled">music_note</span>
        </div>
        <div class="track-info">
          <div class="track-title">
            {{ track.title }}<ModBadges v-if="track.modInfo?.badges" :badges="track.modInfo.badges" />
          </div>
          <div class="track-meta">{{ track.artist }}<span v-if="track.album && !hideAlbum" class="track-meta-album"> · {{ track.album }}</span></div>
        </div>
        <div v-if="!hideAlbum" class="track-album">{{ track.album }}</div>
        <PlaylistSortDetail v-if="sort" :sort="sort" :track="track" :album-shown="!hideAlbum" />
        <div class="track-duration">{{ formatDuration(track.durationMs) }}</div>
        <button
          v-if="!selectionMode"
          type="button"
          class="track-more"
          :aria-label="t('home.more')"
          @click.stop="menuRef?.open($event, track)"
        >
          <span class="material-symbols-rounded">more_vert</span>
        </button>
      </div>
    </div>
    <div v-if="hasMore" ref="sentinel" class="server-sentinel" aria-hidden="true" />
    <TrackContextMenu
      ref="menuRef"
      selectable
      :extra-items="removeItem"
      @play="play"
      @select="enterSelectionMode($event)"
      @action="(id, track) => id === 'remove' && emit('remove', [track])"
    />
    <AddToPlaylistDialog v-model:open="playlistDialogOpen" :tracks="playlistTracks" @added="finishSelection" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.server-sentinel { height: 1px; }

/* 模组说放不了的歌 */
.track-item.disabled > :not(.track-more) { opacity: 0.45; }

.track-item:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }

/* 选到列表深处时操作仍够得着；详情页有自己的吸顶栏，由那里把位置往下推 */
.server-selection {
  position: sticky;
  top: var(--server-selection-top, 4px);
  z-index: 6;
}
</style>
