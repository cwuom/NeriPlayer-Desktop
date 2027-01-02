<script setup lang="ts">
// 歌单页的排序按钮：选按什么排、升序还是降序
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import type { PlaylistSort } from '@/composables/library/usePlaylistSort'
import { createContextMenuItem, createContextMenuSeparator, type ContextMenuActionItem } from '@/utils/contextMenu'
import { PLAYLIST_SORT_DIRECTIONS, PLAYLIST_SORT_LABELS } from './playlistSortText'

const props = defineProps<{ sort: PlaylistSort }>()
const { t } = useI18n()

const MENU_GAP = 6

const menu = ref({ open: false, x: 0, y: 0 })

function choice(id: string, label: string, checked: boolean) {
  return createContextMenuItem(t(label), { id, checked, icon: checked ? 'check' : undefined })
}

const items = computed(() => {
  const { by: current, descending, options } = props.sort
  const [up, down] = PLAYLIST_SORT_DIRECTIONS[current]
  return [
    ...options.flatMap(by => [
      // 从这一项起是播放统计，和歌曲本身的信息隔开
      ...(by === 'plays' ? [createContextMenuSeparator('plays')] : []),
      choice(by, PLAYLIST_SORT_LABELS[by], by === current),
    ]),
    createContextMenuSeparator('direction'),
    choice('ascending', up, !descending),
    choice('descending', down, descending),
  ]
})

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
