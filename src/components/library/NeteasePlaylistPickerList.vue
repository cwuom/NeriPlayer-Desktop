<script setup lang="ts">
// 选择网易云歌单的列表，本地歌单同步与播放页收藏共用
import { useI18n } from 'vue-i18n'
import type { NeteaseSyncPlaylistsError } from '@/composables/useNeteaseSyncPlaylists'
import type { NeteaseRemotePlaylist } from '@/modules/netease/playlistSync'

defineProps<{
  playlists: NeteaseRemotePlaylist[]
  loading: boolean
  error: NeteaseSyncPlaylistsError | null
  disabled?: boolean
}>()

const emit = defineEmits<{
  select: [playlist: NeteaseRemotePlaylist]
  retry: []
}>()

const { t } = useI18n()

const ERROR_KEYS: Record<NeteaseSyncPlaylistsError, string> = {
  load_failed: 'library.netease_sync_load_failed',
  empty: 'library.netease_sync_no_playlists',
  login_required: 'library.netease_sync_login_required',
}
</script>

<template>
  <div class="nsp">
    <div v-if="loading" class="nsp-state" role="status">
      <span class="material-symbols-rounded nsp-spin">progress_activity</span>
      <span>{{ t('library.netease_sync_loading_playlists') }}</span>
    </div>
    <div v-else-if="error" class="nsp-state">
      <span class="material-symbols-rounded">{{ error === 'empty' ? 'playlist_remove' : 'error' }}</span>
      <span>{{ t(ERROR_KEYS[error]) }}</span>
      <button v-if="error === 'load_failed'" type="button" class="nsp-retry" @click="emit('retry')">
        {{ t('player.retry') }}
      </button>
    </div>
    <ul v-else class="nsp-list">
      <li v-for="playlist in playlists" :key="playlist.id">
        <button type="button" class="nsp-item" :disabled="disabled" @click="emit('select', playlist)">
          <span class="nsp-icon material-symbols-rounded filled" aria-hidden="true">queue_music</span>
          <span class="nsp-info">
            <span class="nsp-name">{{ playlist.name }}</span>
            <span class="nsp-count">{{ t('library.track_count', { count: Math.max(0, playlist.trackCount) }) }}</span>
          </span>
        </button>
      </li>
    </ul>
  </div>
</template>

<style scoped lang="scss">
.nsp {
  display: flex;
  flex-direction: column;
  min-height: 0;
  white-space: normal;
}

.nsp-state {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  padding: 28px 16px;
  text-align: center;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-14);

  .material-symbols-rounded { font-size: 28px; opacity: 0.7; }
}

.nsp-spin {
  color: var(--md-primary);
  animation: nsp-spin 800ms linear infinite;
}

@keyframes nsp-spin {
  to { transform: rotate(360deg); }
}

@media (prefers-reduced-motion: reduce) {
  .nsp-spin { animation: none; }
}

.nsp-retry {
  margin-top: 4px;
  padding: 6px 16px;
  border-radius: var(--radius-full);
  background: var(--md-surface-container-high);
  color: var(--md-primary);
  font-size: var(--fs-13);
  font-weight: 600;

  &:hover { background: color-mix(in srgb, var(--md-primary) 10%, var(--md-surface-container-high)); }
}

.nsp-list {
  display: flex;
  flex-direction: column;
  gap: 2px;
  margin: 0;
  padding: 0;
  list-style: none;
  overflow-y: auto;
  overscroll-behavior: contain;
}

.nsp-item {
  width: 100%;
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 12px;
  border-radius: var(--radius-md);
  color: var(--md-on-surface);
  text-align: left;
  cursor: pointer;
  transition: background 150ms;

  &:hover:not(:disabled),
  &:focus-visible { background: var(--md-surface-container); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
  &:disabled { cursor: default; opacity: 0.6; }
}

.nsp-icon {
  width: 40px;
  height: 40px;
  display: grid;
  place-items: center;
  flex-shrink: 0;
  border-radius: var(--radius-md);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface-variant);
  font-size: 20px;
}

.nsp-info {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
}

.nsp-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--fs-14);
  font-weight: 500;
}

.nsp-count {
  margin-top: 2px;
  font-size: var(--fs-12);
  color: var(--md-on-surface-variant);
}
</style>
