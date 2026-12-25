<script setup lang="ts">
// 一页内容：歌排成列表，歌单、专辑和歌手排成卡片
import { computed, useTemplateRef } from 'vue'
import { useI18n } from 'vue-i18n'
import ServerCardGrid from '@/components/server/ServerCardGrid.vue'
import ServerSongList from '@/components/server/ServerSongList.vue'
import type { ModItems } from '@/modules/mods/source/collections'
import { cardsOf } from './modCards'

const props = defineProps<{ items: ModItems, resetKey: string, row?: boolean }>()
const { t } = useI18n()
const cards = computed(() => cardsOf(props.items, t))
const songList = useTemplateRef<InstanceType<typeof ServerSongList>>('songList')
defineExpose({ enterSelectionMode: () => songList.value?.enterSelectionMode() })
</script>

<template>
  <ServerCardGrid v-if="cards.length" :cards="cards" :reset-key="resetKey" :row="row" />
  <ServerSongList v-if="items.songs.length" ref="songList" :tracks="items.songs" :reset-key="resetKey" />
</template>
