<script setup lang="ts">
// 更多面板的「添加到网易云歌单」子视图（对齐 Android NowPlayingNeteasePlaylistOwner）：
// 打开时锁定当前歌曲，提交前切歌或换源就退回主菜单；提交后面板收起，写入在后台继续
import { computed, onBeforeUnmount, onMounted, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useAuthStore } from '@/stores/auth'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import { useNeteasePlaylistCollection, useNeteaseSyncPlaylists } from '@/composables/useNeteaseSyncPlaylists'
import { neteaseCollectionSong, type NeteaseRemotePlaylist } from '@/modules/netease/playlistSync'
import NeteasePlaylistPickerList from '../library/NeteasePlaylistPickerList.vue'
import { useNowPlayingSheetContext } from './sheetContext'

const player = usePlayerStore()
const auth = useAuthStore()
const toast = useToastStore()
const { t } = useI18n()
const { goBackToMain, hideMoreSheet } = useNowPlayingSheetContext()
const picker = useNeteaseSyncPlaylists()
const { collecting, collect } = useNeteasePlaylistCollection()

const currentSong = computed(() => neteaseCollectionSong(player.currentTrack, player.audioInfo))
const lockedId = currentSong.value?.neteaseId ?? null

watch(currentSong, song => {
  if (song?.neteaseId !== lockedId) goBackToMain()
})

onMounted(() => {
  if (lockedId === null) goBackToMain()
  else void picker.load()
})
onBeforeUnmount(() => picker.cancel())

function select(playlist: NeteaseRemotePlaylist) {
  const song = currentSong.value
  if (!song || song.neteaseId !== lockedId) {
    goBackToMain()
    return
  }
  if (!auth.netease.loggedIn) {
    toast.error(t('player.netease_playlist_login_required'))
    return
  }
  if (collect(playlist, song)) hideMoreSheet()
}
</script>

<template>
  <div class="np-more-sub-header">
    <button class="np-more-back" :aria-label="t('common.back')" @click="goBackToMain()">
      <span class="material-symbols-rounded">arrow_back</span>
    </button>
    <h4 class="np-more-title">{{ t('library.netease_sync_picker_title') }}</h4>
  </div>
  <NeteasePlaylistPickerList
    class="np-netease-playlists"
    :playlists="picker.playlists.value"
    :loading="picker.loading.value"
    :error="picker.error.value"
    :disabled="collecting"
    @select="select"
    @retry="picker.load()"
  />
</template>

<style scoped lang="scss">
.np-netease-playlists {
  max-height: min(56vh, 460px);
}
</style>
