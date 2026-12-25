<script setup lang="ts">
// 多选工具条最后的按钮，点开是模组能对选中的这些歌做的事。没有这样的模组时不显示
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ContextMenu from '@/components/ui/ContextMenu.vue'
import { modMenuItems, runModMenuItem, songsSubject } from '@/stores/mods/app/menu'
import type { TrackInfo } from '@/types/track'
import { isContextMenuSeparator, type ContextMenuActionItem } from '@/utils/contextMenu'
import ModMenuIcon from './ModMenuIcon.vue'

const props = defineProps<{ tracks: readonly TrackInfo[] }>()
const { t } = useI18n()
const place = ref({ open: false, x: 0, y: 0 })
const subject = computed(() => songsSubject(props.tracks))
const items = computed(() => modMenuItems(subject.value).filter(item => !isContextMenuSeparator(item)))

function open(event: MouseEvent) {
  const { left, bottom } = (event.currentTarget as HTMLElement).getBoundingClientRect()
  place.value = { open: true, x: left, y: bottom + 4 }
}
const run = (item: ContextMenuActionItem) => { runModMenuItem(item.id, subject.value) }
</script>

<template>
  <template v-if="items.length">
    <button type="button" class="mod-selection" :title="t('mods.page_title')" :aria-label="t('mods.page_title')" aria-haspopup="menu" @click="open">
      <span class="material-symbols-rounded">extension</span>
    </button>
    <ContextMenu v-model:open="place.open" :x="place.x" :y="place.y" :items="items" @click="run">
      <template #icon="{ item }"><ModMenuIcon :item="item" :subject="subject" /></template>
    </ContextMenu>
  </template>
</template>

<style scoped>
.mod-selection { width: 34px; height: 34px; display: inline-flex; align-items: center; justify-content: center; border: 0; border-radius: 50%; background: transparent; color: inherit; cursor: pointer; }
.mod-selection:hover { background: color-mix(in srgb, currentColor 12%, transparent); }
.mod-selection .material-symbols-rounded { font-size: 19px; }
</style>
