<script setup lang="ts">
// 更多面板的「添加到网易云歌单」子视图（对齐 Android NowPlayingNeteasePlaylistOwner）：
// 锁定主菜单点击时的那首歌，挂载前或提交前切歌、换源就退回主菜单；提交后面板收起，写入在后台继续。
// 同一首歌断流重载时留在选择器里，只在重载期间禁止提交
import { computed, onBeforeUnmount, onMounted, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useAuthStore } from '@/stores/auth'
import { useToastStore } from '@/stores/toast'
import { useNeteasePlaylistCollection, useNeteaseSyncPlaylists } from '@/composables/useNeteaseSyncPlaylists'
import type { NeteaseRemotePlaylist } from '@/modules/netease/playlistSync'
import NeteasePlaylistPickerList from '../library/NeteasePlaylistPickerList.vue'
import { useNowPlayingSheetContext } from './sheetContext'

const props = defineProps<{ lockedId: number | null }>()
const auth = useAuthStore()
const toast = useToastStore()
const { t } = useI18n()
const { goBackToMain, hideMoreSheet } = useNowPlayingSheetContext()
const picker = useNeteaseSyncPlaylists()
const { collecting, collect, currentSong, selectedId, audioPending } = useNeteasePlaylistCollection()
const lockedId = props.lockedId

/** 切了歌、或装载完却不能收藏（换源、回退本地）就是 left；同一首还在重载是 pending */
const lockState = computed<'left' | 'pending' | 'ready'>(() => {
  if (lockedId === null || selectedId.value !== lockedId) return 'left'
  if (audioPending.value) return 'pending'
  return currentSong.value?.neteaseId === lockedId ? 'ready' : 'left'
})

watch(lockState, state => {
  if (state === 'left') goBackToMain()
})

onMounted(() => {
  if (lockState.value === 'left') goBackToMain()
  else void picker.load()
})
onBeforeUnmount(() => picker.cancel())

function select(playlist: NeteaseRemotePlaylist) {
  const song = currentSong.value
  if (lockState.value !== 'ready' || !song) {
    if (lockState.value === 'left') goBackToMain()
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
    :disabled="collecting || lockState !== 'ready'"
    @select="select"
    @retry="picker.load()"
  />
</template>

<style scoped lang="scss">
.np-netease-playlists {
  max-height: min(56vh, 460px);
}
</style>
