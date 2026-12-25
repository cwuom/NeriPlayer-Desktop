<script setup lang="ts">
// 右键菜单，后面接着模组加的操作。各处自己的菜单换成它，不用每一处都接一遍
import { computed } from 'vue'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import { modMenuItems, runModMenuItem, songSubject, type MenuSubject } from '@/stores/mods/app/menu'
import { radioMenuItems, runRadioMenuItem } from '@/stores/mods/app/radioMenu'
import type { TrackInfo } from '@/types/track'
import { createContextMenuSeparator, type ContextMenuActionItem, type ContextMenuItem } from '@/utils/contextMenu'
import ModMenuIcon from './ModMenuIcon.vue'

const props = defineProps<{
  open: boolean
  x: number
  y: number
  items: readonly ContextMenuItem[]
  /** 菜单说的是这首歌 */
  track?: TrackInfo | null
  /** 菜单说的是歌单这样的东西，或者几首歌 */
  subject?: MenuSubject | null
}>()
const emit = defineEmits<{ 'update:open': [open: boolean], close: [], click: [item: ContextMenuActionItem] }>()

const about = computed(() => props.subject ?? (props.track ? songSubject(props.track) : null))
const all = computed(() => {
  const radio = props.track ? radioMenuItems(props.track) : []
  return [...props.items, ...(radio.length ? [createContextMenuSeparator('radio'), ...radio] : []), ...modMenuItems(about.value)]
})

/** 有的菜单一关就忘了点的是谁，所以先做事再通知 */
function press(item: ContextMenuActionItem) {
  const mine = runModMenuItem(item.id, about.value) || (!!props.track && runRadioMenuItem(item.id, props.track))
  if (!mine) emit('click', item)
}
</script>

<template>
  <ContextMenu :open="open" :x="x" :y="y" :items="all" @update:open="emit('update:open', $event)" @close="emit('close')" @click="press">
    <template #icon="{ item }"><ModMenuIcon :item="item" :subject="about" /></template>
  </ContextMenu>
</template>
