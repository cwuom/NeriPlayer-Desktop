<script setup lang="ts">
import { ref, watch, nextTick, onMounted } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { useI18n } from 'vue-i18n'
import type { TrackInfo } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import M3Input from '@/components/ui/M3Input.vue'
import BilibiliCoverImage from '@/components/BilibiliCoverImage.vue'
import ModAddTargets from '@/components/mods/source/ModAddTargets.vue'
import LibraryLoadFailed from '@/components/library/LibraryLoadFailed.vue'
import { localPlaylistDisplayName } from '@/modules/library/localPlaylists'
import { toBackendTrack } from '@/modules/lyrics/syncTrackPayload'
import { useDialogFocus } from '@/composables/useDialogFocus'
import { useEscapeClose } from '@/composables/useEscapeClose'
import { isBackendCover } from '@/utils/cover/serverCover'
import { createLogger } from '@/utils/logger'
import { runPageWork } from '@/modules/persistence/pageWork'

const log = createLogger('add-to-playlist')

const props = defineProps<{
  open: boolean
  track?: TrackInfo | null
  tracks?: TrackInfo[]
  /** 按 tracks 自带的加入时间排进歌单，否则都算刚加入，放在最前面 */
  keepAddedAt?: boolean
}>()

const emit = defineEmits<{
  'update:open': [value: boolean]
  /** 真的加进去了才发出，取消或失败时没有 */
  added: [tracks: TrackInfo[]]
}>()

const { t } = useI18n()
const toast = useToastStore()
const systemPlaylistLabels = () => ({ favorites: t('library.liked_songs'), localFiles: t('library.local_files') })

interface PlaylistInfo {
  id: number
  name: string
  track_count: number
  modified_at: number
  cover_url: string | null
}

/// B 站图床带防盗链，必须走后端代理组件；其余来源直接 img
/// B 站图床要带 Referer，音乐服务器要由后端签名：两种都不能直接交给 <img>
function needsCoverProxy(url: string | null): boolean {
  return !!url && (/hdslb\.com/.test(url) || isBackendCover(url))
}

/// 加载失败的封面回退到图标，避免破图占位
const failedCovers = ref(new Set<number>())
function markCoverFailed(id: number) {
  failedCovers.value.add(id)
  failedCovers.value = new Set(failedCovers.value)
}
function coverFor(pl: PlaylistInfo): string | null {
  if (!pl.cover_url || failedCovers.value.has(pl.id)) return null
  return pl.cover_url
}

const playlists = ref<PlaylistInfo[]>([])
const loadFailure = ref('')
const isLoading = ref(false)
const isSubmitting = ref(false)
const showCreateInput = ref(false)
const newName = ref('')
const createInputRef = ref<InstanceType<typeof M3Input>>()
let loadRequest: Promise<void> | null = null

// 打开时加载歌单列表
watch(() => props.open, async (isOpen) => {
  if (isOpen) {
    showCreateInput.value = false
    newName.value = ''
    void loadPlaylists()
  }
})

async function loadPlaylists() {
  if (loadRequest) return loadRequest
  isLoading.value = playlists.value.length === 0
  loadRequest = invoke<PlaylistInfo[]>('list_playlists')
    .then(result => {
      playlists.value = result
      loadFailure.value = ''
    })
    .catch(e => {
      if (playlists.value.length === 0) loadFailure.value = String(e)
      log.error('Load local playlists failed:', e)
    })
    .finally(() => {
      isLoading.value = false
      loadRequest = null
    })
  try {
    await loadRequest
  } catch { /* 错误已记录 */ }
}

function targetTracks(): TrackInfo[] {
  if (props.tracks?.length) return props.tracks
  return props.track ? [props.track] : []
}

async function saveTracks(playlistId: number, targets: TrackInfo[]) {
  if (targets.length === 1 && !props.keepAddedAt) {
    await invoke('add_to_playlist', { playlistId, track: toBackendTrack(targets[0]) })
  } else {
    await invoke('add_tracks_to_playlist', { playlistId, tracks: targets.map(toBackendTrack), keepAddedAt: props.keepAddedAt })
  }
}

async function addToPlaylist(playlistId: number) {
  const targets = targetTracks()
  if (targets.length === 0 || isSubmitting.value) return
  isSubmitting.value = true
  try {
    await saveTracks(playlistId, targets)
    toast.success(t('library.added_to_playlist'))
    emit('added', targets)
    emit('update:open', false)
  } catch (e) {
    log.error('Add to playlist failed:', e)
    toast.error(t('library.add_to_playlist_failed'))
  } finally {
    isSubmitting.value = false
  }
}

function toggleCreateInput() {
  showCreateInput.value = !showCreateInput.value
  if (showCreateInput.value) {
    void nextTick(() => createInputRef.value?.focus())
  }
}

async function createAndAdd() {
  const targets = targetTracks()
  if (!newName.value.trim() || targets.length === 0 || isSubmitting.value) return
  isSubmitting.value = true
  try {
    await runPageWork(async () => {
      const pl = await invoke<PlaylistInfo>('create_playlist', { name: newName.value.trim() })
      await saveTracks(pl.id, targets)
    })
    toast.success(t('library.added_to_playlist'))
    emit('added', targets)
    emit('update:open', false)
  } catch (e) {
    log.error('Create & add failed:', e)
    toast.error(t('library.add_to_playlist_failed'))
    void loadPlaylists()
  } finally {
    isSubmitting.value = false
  }
}

function close() {
  emit('update:open', false)
}

// 消费掉 ESC, 阻止全局快捷键继续关闭下层 (对齐 Android 返回语义)
useEscapeClose(() => props.open, close)
const panelRef = ref<HTMLElement>()
const { keepTabInside } = useDialogFocus(() => props.open, panelRef)

onMounted(() => {
  void loadPlaylists()
})

</script>

<template>
  <Teleport to="body">
    <Transition name="dialog">
      <div v-if="open" class="atp-overlay" @click="close">
        <div
          ref="panelRef"
          class="atp-dialog"
          role="dialog"
          aria-modal="true"
          :aria-label="t('player.add_to_local_playlist')"
          tabindex="-1"
          @click.stop
          @keydown.tab="keepTabInside"
        >
          <div class="atp-header">
            <span class="material-symbols-rounded" style="font-size: 24px; color: var(--md-primary)">playlist_add</span>
            <h3 class="atp-title">{{ t('player.add_to_local_playlist') }}</h3>
            <button class="atp-close-btn" :title="t('common.close')" @click="close">
              <span class="material-symbols-rounded">close</span>
            </button>
          </div>

          <!-- 快速新建 -->
          <div class="atp-create" role="button" tabindex="0" data-press :aria-expanded="showCreateInput" @click="toggleCreateInput">
            <div class="atp-create-icon">
              <span class="material-symbols-rounded" aria-hidden="true">add</span>
            </div>
            <span class="atp-create-label">{{ t('library.create_playlist') }}</span>
          </div>

          <div v-if="showCreateInput" class="atp-create-input">
            <M3Input
              ref="createInputRef"
              v-model="newName"
              :placeholder="t('library.playlist_name_placeholder')"
              :maxlength="50"
              @enter="createAndAdd"
            />
            <button
              class="atp-create-btn"
              :title="t('common.confirm')"
              :disabled="!newName.trim() || isSubmitting"
              @click="createAndAdd"
            >
              <span class="material-symbols-rounded">check</span>
            </button>
          </div>

          <ModAddTargets :tracks="targetTracks()" @done="close" />

          <!-- 歌单列表 -->
          <TransitionGroup v-if="playlists.length > 0" tag="div" name="atp-list" class="atp-list" appear>
            <div
              v-for="(pl, index) in playlists"
              :key="pl.id"
              class="atp-item"
              :style="{ '--atp-index': Math.min(index, 12) }"
              :class="{ disabled: isSubmitting }"
              @click="addToPlaylist(pl.id)"
            >
              <div class="atp-item-icon" :class="{ 'has-cover': coverFor(pl) }">
                <BilibiliCoverImage
                  v-if="coverFor(pl) && needsCoverProxy(pl.cover_url)"
                  :src="pl.cover_url!"
                  class="atp-item-cover"
                >
                  <span class="material-symbols-rounded filled" style="font-size: 20px">queue_music</span>
                </BilibiliCoverImage>
                <img
                  v-else-if="coverFor(pl)"
                  :src="pl.cover_url!"
                  referrerpolicy="no-referrer"
                  loading="lazy"
                  class="atp-item-cover"
                  alt=""
                  @error="markCoverFailed(pl.id)"
                />
                <span v-else class="material-symbols-rounded filled" style="font-size: 20px">queue_music</span>
              </div>
              <div class="atp-item-info" role="button" tabindex="0" data-press>
                <div class="atp-item-name">{{ localPlaylistDisplayName(pl, systemPlaylistLabels()) }}</div>
                <div class="atp-item-count">{{ t('library.track_count', { count: pl.track_count }) }}</div>
              </div>
            </div>
          </TransitionGroup>

          <div v-else-if="isLoading" class="atp-loading" role="status">
            <span class="material-symbols-rounded">progress_activity</span>
          </div>

          <LibraryLoadFailed v-else-if="loadFailure" :error="loadFailure" @retry="loadPlaylists" />

          <div v-else class="atp-empty">
            <p>{{ t('library.playlist_empty_title') }}</p>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped lang="scss">
.atp-overlay {
  position: fixed;
  inset: 0;
  z-index: 9000;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgb(0 0 0 / 0.32);
  -webkit-backdrop-filter: blur(6px) saturate(1.1);
  backdrop-filter: blur(6px) saturate(1.1);
}

.atp-dialog {
  width: 380px;
  max-width: calc(100vw - 48px);
  height: min(70vh, 640px);
  max-height: calc(100vh - 48px);
  background: var(--clean-dialog-surface);
  border-radius: var(--radius-xl);
  padding: 24px;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  box-shadow: var(--shadow-3), 0 0 0 1px var(--hairline);
}

.atp-header {
  display: flex;
  align-items: center;
  gap: 12px;
  margin-bottom: 20px;
}

.atp-title {
  flex: 1;
  min-width: 0;
  font-size: 20px;
  font-weight: 600;
}

.atp-close-btn {
  width: 40px;
  height: 40px;
  margin: -8px -8px -8px 0;
  border-radius: var(--radius-full);
  display: grid;
  place-items: center;
  flex: 0 0 auto;
  color: var(--md-on-surface-variant);
  transition: background 150ms;

  &:hover { background: var(--md-surface-container); }
}

.atp-create {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 12px;
  border-radius: var(--radius-md);
  cursor: pointer;
  transition: background 150ms;
  margin-bottom: 4px;

  &:hover { background: var(--md-surface-container); }
}

.atp-create-icon {
  width: 40px;
  height: 40px;
  border-radius: var(--radius-md);
  background: var(--md-primary-container);
  color: var(--md-on-primary-container);
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.atp-create-label {
  font-size: var(--fs-14);
  font-weight: 600;
  color: var(--md-primary);
}

.atp-create-input {
  display: flex;
  align-items: flex-end;
  gap: 8px;
  padding: 8px 12px;
  margin-bottom: 8px;

  :deep(.m3-input) {
    flex: 1;
    min-width: 0;
  }
}

.atp-create-btn {
  width: 40px;
  height: 40px;
  margin-bottom: 2px;
  border-radius: var(--radius-full);
  background: var(--md-primary);
  color: var(--md-on-primary);
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  cursor: pointer;
  transition: opacity 150ms;

  &:disabled { opacity: 0.38; pointer-events: none; }
  &:hover { opacity: 0.9; }
}

.atp-list {
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow-y: auto;
  overscroll-behavior: contain;
  scrollbar-width: none;
  gap: 2px;

  &::-webkit-scrollbar { display: none; }
}

.atp-item {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 12px;
  border-radius: var(--radius-md);
  cursor: pointer;
  transition: background 150ms;

  &:hover { background: var(--md-surface-container); }
  &.disabled { pointer-events: none; opacity: 0.6; }
}

.atp-item-icon {
  width: 40px;
  height: 40px;
  border-radius: var(--radius-md);
  background: var(--md-surface-container-high);
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  color: var(--md-on-surface-variant);
  overflow: hidden;

  &.has-cover { background: var(--md-surface-container); }
}

.atp-item-cover {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

:deep(.atp-item-cover img) {
  width: 100%;
  height: 100%;
  object-fit: cover;
  display: block;
}

.atp-item-info { flex: 1; min-width: 0; }

.atp-item-name {
  font-size: var(--fs-14);
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.atp-item-count {
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
  margin-top: 2px;
}

.atp-empty {
  text-align: center;
  padding: 24px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-14);
}

.atp-loading {
  flex: 1;
  display: grid;
  place-items: center;
  color: var(--md-primary);

  .material-symbols-rounded {
    animation: atp-spin 800ms linear infinite;
  }
}

@keyframes atp-spin {
  to { transform: rotate(360deg); }
}

// 列表项逐项浮现（appear），刷新/增删时也走同一过渡
.atp-list-enter-active {
  transition:
    opacity 240ms ease-out,
    transform 280ms cubic-bezier(0.05, 0.7, 0.1, 1);
  transition-delay: calc(var(--atp-index, 0) * 24ms);
}
.atp-list-enter-from {
  opacity: 0;
  transform: translateY(8px);
}
.atp-list-leave-active {
  transition: opacity 120ms ease-in;
  position: absolute;
}
.atp-list-leave-to { opacity: 0; }

@media (prefers-reduced-motion: reduce) {
  .atp-list-enter-active,
  .atp-list-leave-active { transition: none; }
}

// 过渡动画
.dialog-enter-active {
  transition: opacity 200ms ease-out;
  .atp-dialog { transition: transform 300ms cubic-bezier(0.05, 0.7, 0.1, 1), opacity 200ms; }
}
.dialog-leave-active {
  transition: opacity 150ms ease-in;
  .atp-dialog { transition: transform 200ms cubic-bezier(0.3, 0, 0.8, 0.15), opacity 150ms; }
}
.dialog-enter-from {
  opacity: 0;
  .atp-dialog { transform: scale(0.85); opacity: 0; }
}
.dialog-leave-to {
  opacity: 0;
  .atp-dialog { transform: scale(0.92); opacity: 0; }
}
</style>
