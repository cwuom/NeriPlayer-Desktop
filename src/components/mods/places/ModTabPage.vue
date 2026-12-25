<script setup lang="ts">
// 一个标签里的整页内容
import { onActivated, onBeforeUnmount, onDeactivated } from 'vue'
import { providePage } from '@/components/mods/page/scene'
import type { ModTab } from '@/stores/mods/places'
import { keepModPage, takeModPage } from '@/stores/mods/screen/pages'
import ModPageActions from './ModPageActions.vue'
import ModPageBody from './ModPageBody.vue'

const props = defineProps<{ tab: ModTab }>()
// 换到别的标签再回来，还是原来那一页
const key = `tab:${props.tab.key}:${JSON.stringify(props.tab.page)}`
const page = takeModPage(key, { modId: props.tab.modId, target: props.tab.page })
providePage(page)
onActivated(() => page.setShown(true))
onDeactivated(() => page.setShown(false))
onBeforeUnmount(() => keepModPage(key, page))
</script>

<template>
  <div class="mod-tab-page" :style="{ '--page-inset': `${page.inset}px` }">
    <div v-if="page.state.value.actions.length" class="actions"><ModPageActions /></div>
    <ModPageBody />
  </div>
</template>

<style scoped>
.mod-tab-page { max-width: 1040px; margin: 0 auto; padding: 4px var(--page-inset) 28px; }
.actions { display: flex; justify-content: flex-end; gap: 4px; margin-bottom: 6px; }
</style>
