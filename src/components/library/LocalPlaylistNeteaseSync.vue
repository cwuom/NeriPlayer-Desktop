<script setup lang="ts">
// 本地歌单同步到网易云（对齐 Android LocalPlaylistDetailScreen 的两条入口）：
// 收藏页整单比对后同步到「我喜欢的音乐」，多选时同步到自建歌单
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import NeteasePlaylistPickerList from './NeteasePlaylistPickerList.vue'
import { useIncrementalList } from '@/composables/useIncrementalList'
import { useNeteaseSyncPlaylists } from '@/composables/useNeteaseSyncPlaylists'
import { useToastStore } from '@/stores/toast'
import {
  neteaseSyncCandidates,
  neteaseSyncMessageText,
  neteaseSyncResultText,
  pendingSyncTracks,
  prepareNeteaseSyncPlan,
  syncTracksToNetease,
  type NeteaseRemotePlaylist,
  type NeteaseSyncMessage,
  type NeteaseSyncResult,
} from '@/modules/netease/playlistSync'
import { filterAndRank, trackSearchTokens } from '@/modules/search/textMatcher'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const emit = defineEmits<{
  'update:busy': [busy: boolean]
  /** 开始写入自建歌单，页面据此退出多选 */
  started: []
}>()

const log = createLogger('netease-sync')
const { t } = useI18n()
const toast = useToastStore()
const picker = useNeteaseSyncPlaylists()

const RESULT_TOAST_MS = 6000
const PROBLEM_MESSAGES = new Set<NeteaseSyncMessage>(['compare_failed', 'login_required'])

const busy = ref(false)
const likedConfirmOpen = ref(false)
let likedSource: TrackInfo[] = []
const previewOpen = ref(false)
const previewTracks = ref<TrackInfo[]>([])
const previewQuery = ref('')
const previewSelected = ref<Set<string>>(new Set())
const pickerOpen = ref(false)
let pickerTracks: TrackInfo[] = []
const partial = ref<{ target: NeteaseRemotePlaylist; tracks: TrackInfo[]; unsupported: number } | null>(null)

function setBusy(value: boolean) {
  busy.value = value
  emit('update:busy', value)
}

function trackKey(track: TrackInfo): string {
  return track.playlistKey || `${track.id}|${track.album}`
}

const filteredPreview = computed(() => filterAndRank(previewQuery.value, previewTracks.value, trackSearchTokens))
const { visibleItems: visiblePreview, onScroll: onPreviewScroll } = useIncrementalList(() => filteredPreview.value)
const selectedPreview = computed(() => previewTracks.value.filter(track => previewSelected.value.has(trackKey(track))))
const allFilteredSelected = computed(() =>
  filteredPreview.value.length > 0 && filteredPreview.value.every(track => previewSelected.value.has(trackKey(track))))

function togglePreview(track: TrackInfo) {
  const next = new Set(previewSelected.value)
  const key = trackKey(track)
  if (next.has(key)) next.delete(key)
  else next.add(key)
  previewSelected.value = next
}

function toggleAllFiltered() {
  const next = new Set(previewSelected.value)
  const select = !allFilteredSelected.value
  for (const track of filteredPreview.value) {
    if (select) next.add(trackKey(track))
    else next.delete(trackKey(track))
  }
  previewSelected.value = next
}

function showMessage(message: NeteaseSyncMessage) {
  const text = neteaseSyncMessageText(message, t)
  if (PROBLEM_MESSAGES.has(message)) toast.error(text)
  else toast.show(text)
}

function showResult(result: NeteaseSyncResult, options: { unsupportedCount?: number; targetName?: string } = {}) {
  const text = neteaseSyncResultText(result, t, options)
  const problem = result.failed > 0 || (result.message !== null && PROBLEM_MESSAGES.has(result.message))
  if (problem) toast.error(text, RESULT_TOAST_MS)
  else toast.success(text, RESULT_TOAST_MS)
}

function syncFailed(error: unknown) {
  log.warn('netease sync failed:', summarizeLogError(error))
  toast.error(t('library.netease_sync_failed'))
}

/** 收藏页：先确认，再与「我喜欢的音乐」比对，列出云端还没有的歌供勾选 */
function startLikedSync(tracks: readonly TrackInfo[]) {
  if (busy.value) return
  if (tracks.length === 0) {
    showMessage('empty_songs')
    return
  }
  likedSource = [...tracks]
  likedConfirmOpen.value = true
}

async function compareLiked() {
  likedConfirmOpen.value = false
  if (busy.value) return
  setBusy(true)
  toast.show(t('library.netease_sync_comparing'))
  try {
    const plan = await prepareNeteaseSyncPlan(likedSource, null)
    const pending = pendingSyncTracks(plan, likedSource)
    if (pending.length === 0) {
      showMessage(plan.message ?? 'all_synced')
      return
    }
    previewTracks.value = pending
    previewSelected.value = new Set(pending.map(trackKey))
    previewQuery.value = ''
    previewOpen.value = true
  } catch (error) {
    syncFailed(error)
  } finally {
    setBusy(false)
  }
}

async function syncPreviewSelection() {
  const tracks = selectedPreview.value
  if (busy.value || tracks.length === 0) return
  previewOpen.value = false
  setBusy(true)
  toast.show(t('library.netease_sync_running'))
  try {
    showResult(await syncTracksToNetease(tracks, null))
  } catch (error) {
    syncFailed(error)
  } finally {
    setBusy(false)
  }
}

/** 多选：只同步能认出网易云 id 的歌，其余跳过前先确认（对齐 Android openNeteaseRemotePlaylistPicker） */
function startPlaylistSync(tracks: readonly TrackInfo[]) {
  if (busy.value || tracks.length === 0) return
  if (neteaseSyncCandidates(tracks).length === 0) {
    showMessage('no_supported_songs')
    return
  }
  pickerTracks = [...tracks]
  pickerOpen.value = true
  void picker.load()
}

function closePicker() {
  picker.cancel()
  pickerOpen.value = false
}

function selectPlaylist(target: NeteaseRemotePlaylist) {
  const tracks = neteaseSyncCandidates(pickerTracks)
  const unsupported = pickerTracks.length - tracks.length
  closePicker()
  if (unsupported > 0) partial.value = { target, tracks, unsupported }
  else void syncToPlaylist(target, tracks, 0)
}

function confirmPartial() {
  const pending = partial.value
  partial.value = null
  if (pending) void syncToPlaylist(pending.target, pending.tracks, pending.unsupported)
}

async function syncToPlaylist(target: NeteaseRemotePlaylist, tracks: TrackInfo[], unsupportedCount: number) {
  if (busy.value || tracks.length === 0) return
  setBusy(true)
  emit('started')
  toast.show(t('library.netease_sync_running'))
  try {
    showResult(await syncTracksToNetease(tracks, target.id), { unsupportedCount, targetName: target.name })
  } catch (error) {
    syncFailed(error)
  } finally {
    setBusy(false)
  }
}

defineExpose({ startLikedSync, startPlaylistSync })
</script>

<template>
  <M3Dialog
    v-model:open="likedConfirmOpen"
    :title="t('library.netease_sync_confirm_title')"
    icon="sync"
    @confirm="compareLiked"
  >
    <p>{{ t('library.netease_sync_confirm_message') }}</p>
  </M3Dialog>

  <M3Dialog
    v-model:open="previewOpen"
    :title="t('library.netease_sync_preview_title')"
    icon="cloud_upload"
    :confirm-text="t('library.netease_sync_preview_confirm', { count: selectedPreview.length })"
    :confirm-disabled="busy || selectedPreview.length === 0"
    @confirm="syncPreviewSelection"
  >
    <div class="nss-preview">
      <p class="nss-summary">
        {{ t('library.netease_sync_preview_summary', { count: previewTracks.length, selected: selectedPreview.length }) }}
      </p>
      <div class="nss-toolbar">
        <label class="nss-search">
          <span class="material-symbols-rounded" aria-hidden="true">search</span>
          <input
            v-model="previewQuery"
            :placeholder="t('player.search_tracks')"
            :aria-label="t('player.search_tracks')"
            @keydown.enter.prevent
          />
        </label>
        <button
          type="button"
          class="nss-select-all"
          :title="allFilteredSelected ? t('common.deselect_all') : t('common.select_all')"
          :aria-label="allFilteredSelected ? t('common.deselect_all') : t('common.select_all')"
          @click="toggleAllFiltered"
        >
          <span class="material-symbols-rounded">{{ allFilteredSelected ? 'deselect' : 'select_all' }}</span>
        </button>
      </div>
      <ul class="nss-list" @scroll.passive="onPreviewScroll">
        <li v-for="track in visiblePreview" :key="trackKey(track)">
          <button
            type="button"
            class="nss-track"
            role="checkbox"
            :aria-checked="previewSelected.has(trackKey(track))"
            @click="togglePreview(track)"
          >
            <span class="material-symbols-rounded nss-check" :class="{ filled: previewSelected.has(trackKey(track)) }">
              {{ previewSelected.has(trackKey(track)) ? 'check_circle' : 'radio_button_unchecked' }}
            </span>
            <span class="nss-cover">
              <BilibiliCoverImage v-if="track.coverUrl" :src="track.coverUrl" loading="lazy">
                <span class="material-symbols-rounded filled">music_note</span>
              </BilibiliCoverImage>
              <span v-else class="material-symbols-rounded filled">music_note</span>
            </span>
            <span class="nss-info">
              <span class="nss-title">{{ track.title }}</span>
              <span class="nss-artist">{{ track.artist }}</span>
            </span>
          </button>
        </li>
      </ul>
    </div>
  </M3Dialog>

  <M3Dialog
    v-model:open="pickerOpen"
    :title="t('library.netease_sync_picker_title')"
    icon="queue_music"
    @cancel="picker.cancel()"
  >
    <NeteasePlaylistPickerList
      :playlists="picker.playlists.value"
      :loading="picker.loading.value"
      :error="picker.error.value"
      :disabled="busy"
      @select="selectPlaylist"
      @retry="picker.load()"
    />
    <template #actions>
      <button type="button" class="m3-btn tonal" @click="closePicker">{{ t('common.cancel') }}</button>
    </template>
  </M3Dialog>

  <M3Dialog
    :open="partial !== null"
    :title="t('library.netease_sync_partial_confirm_title')"
    icon="sync_problem"
    @update:open="value => { if (!value) partial = null }"
    @confirm="confirmPartial"
  >
    <p v-if="partial">
      {{ t('library.netease_sync_partial_confirm_message', {
        unsupported: partial.unsupported,
        count: partial.tracks.length,
        name: partial.target.name,
      }) }}
    </p>
  </M3Dialog>
</template>

<style scoped lang="scss">
.nss-preview {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 0;
  white-space: normal;
}

.nss-summary {
  margin: 0;
}

.nss-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
}

.nss-search {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 6px;
  height: 36px;
  padding: 0 12px;
  border-radius: var(--radius-full);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface-variant);

  .material-symbols-rounded { font-size: 18px; }

  input {
    flex: 1;
    min-width: 0;
    border: 0;
    background: transparent;
    color: var(--md-on-surface);
    font: inherit;
    font-size: var(--fs-13);
    outline: none;
  }

  &:focus-within { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.nss-select-all {
  width: 36px;
  height: 36px;
  display: grid;
  place-items: center;
  flex-shrink: 0;
  border-radius: 50%;
  color: var(--md-on-surface-variant);

  &:hover { background: var(--md-surface-container); }
  .material-symbols-rounded { font-size: 20px; }
}

.nss-list {
  max-height: min(46vh, 420px);
  margin: 0;
  padding: 0;
  list-style: none;
  overflow-y: auto;
  overscroll-behavior: contain;
}

.nss-track {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 8px;
  border-radius: var(--radius-md);
  color: var(--md-on-surface);
  text-align: left;
  cursor: pointer;

  &:hover,
  &:focus-visible { background: var(--md-surface-container); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.nss-check {
  font-size: 20px;
  color: var(--md-on-surface-variant);

  &.filled { color: var(--md-primary); }
}

.nss-cover {
  width: 36px;
  height: 36px;
  display: grid;
  place-items: center;
  flex-shrink: 0;
  overflow: hidden;
  border-radius: var(--radius-sm);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface-variant);

  .material-symbols-rounded { font-size: 18px; }

  :deep(img) {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
}

.nss-info {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
}

.nss-title,
.nss-artist {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.nss-title {
  font-size: var(--fs-14);
  font-weight: 500;
}

.nss-artist {
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
}
</style>
