<script setup lang="ts">
// 迷你播放器打开的队列、一起听、右键菜单。迷你播放器每次切歌都会换 key 重建，
// 放在它里面的话，歌曲自然播完就会把用户正开着的面板和对话框一起关掉
import { ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { usePlayerStore } from '@/stores/player'
import { createContextMenuItem } from '@/utils/contextMenu'
import QueuePanel from '../QueuePanel.vue'
import ListenTogetherPanel from '../ListenTogetherPanel.vue'
import TrackContextMenu from '../TrackContextMenu.vue'

const emit = defineEmits<{ expand: [] }>()
const player = usePlayerStore()
const { t } = useI18n()

const showQueue = ref(false)
const showLtPanel = ref(false)
const trackMenuRef = ref<InstanceType<typeof TrackContextMenu> | null>(null)

function toggleQueue() {
  showQueue.value = !showQueue.value
  if (showQueue.value) showLtPanel.value = false
}

function openQueue() {
  if (player.hasPlaybackSession && !showQueue.value) toggleQueue()
}

function toggleListenTogether() {
  showLtPanel.value = !showLtPanel.value
  if (showLtPanel.value) showQueue.value = false
}

function trackMenuExtras() {
  return [createContextMenuItem(t('tray.open_now_playing'), { id: 'open-now-playing', icon: 'open_in_full' })]
}

function openTrackMenu(event: MouseEvent) {
  if (player.currentTrack) trackMenuRef.value?.open(event, player.currentTrack)
}

defineExpose({ toggleQueue, openQueue, toggleListenTogether, openTrackMenu })
</script>

<template>
  <Teleport to="body">
    <Transition name="queue-sheet">
      <QueuePanel v-if="showQueue" @close="showQueue = false" />
    </Transition>
  </Teleport>
  <ListenTogetherPanel v-model:open="showLtPanel" />
  <TrackContextMenu
    ref="trackMenuRef"
    :playable="false"
    :extra-items="trackMenuExtras"
    @action="id => id === 'open-now-playing' && emit('expand')"
  />
</template>
