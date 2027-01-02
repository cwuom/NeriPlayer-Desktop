<script setup lang="ts">
// 歌单页的排序按钮：选按什么排、升序还是降序
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import type { PlaylistSort, PlaylistSortBy } from '@/composables/library/usePlaylistSort'
import { createContextMenuItem, createContextMenuSeparator, type ContextMenuActionItem } from '@/utils/contextMenu'

const props = defineProps<{ sort: PlaylistSort }>()
const { t } = useI18n()

const LABELS: Record<PlaylistSortBy, string> = {
  default: 'library.local_sort_default',
  added: 'library.playlist_sort_added',
  title: 'library.local_sort_title',
  artist: 'library.local_sort_artist',
  album: 'library.local_sort_album',
}
const MENU_GAP = 6

const menu = ref({ open: false, x: 0, y: 0 })

function choice(id: string, label: string, checked: boolean) {
  return createContextMenuItem(t(label), { id, checked, icon: checked ? 'check' : undefined })
}

const items = computed(() => [
  ...props.sort.options.map(by => choice(by, LABELS[by], by === props.sort.by)),
  createContextMenuSeparator('direction'),
  choice('ascending', 'download.sort_ascending', !props.sort.descending),
  choice('descending', 'download.sort_descending', props.sort.descending),
])

function openMenu(event: MouseEvent) {
  const rect = (event.currentTarget as HTMLElement).getBoundingClientRect()
  menu.value = { open: true, x: rect.left, y: rect.bottom + MENU_GAP }
}

function pick(item: ContextMenuActionItem) {
  const by = props.sort.options.find(option => option === item.id)
  if (by) props.sort.sortBy(by)
  else props.sort.setDescending(item.id === 'descending')
}
</script>

<template>
  <button
    type="button"
    class="hero-icon-btn"
    :class="{ active: sort.active }"
    :title="t('library.playlist_sort')"
    :aria-label="t('library.playlist_sort')"
    aria-haspopup="menu"
    :aria-expanded="menu.open"
    @click="openMenu"
  >
    <span class="material-symbols-rounded">sort</span>
  </button>
  <ContextMenu v-model:open="menu.open" :x="menu.x" :y="menu.y" :items="items" @click="pick" />
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;
</style>
