<script setup lang="ts">
// 歌手页一个标签里的内容。取过的留着，切回来不用再等
import { countItems, joinItems, type ModArtist, type ModItems } from '@/modules/mods/source/collections'
import type { ModListKind } from '@/modules/mods/types'
import { artistItems } from '@/stores/mods/catalog'
import ModPagedItems from './ModPagedItems.vue'
import { usePagedContent } from './usePagedContent'

const props = defineProps<{ artist: ModArtist, tab: ModListKind, owner: string }>()
const content = usePagedContent<ModItems>({
  key: () => `${props.artist.id}|${props.tab.id}|${props.owner}`,
  load: page => artistItems(props.artist, props.tab, page),
  join: joinItems, size: countItems,
})
</script>

<template>
  <ModPagedItems :content="content" :reset-key="tab.id" />
</template>
