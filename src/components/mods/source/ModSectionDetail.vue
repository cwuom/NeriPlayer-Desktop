<script setup lang="ts">
// 探索页一个分区完整的内容
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import { countItems, joinItems, type ModItems, type ModSection } from '@/modules/mods/source/collections'
import { contentOwnerOf } from '@/modules/mods/source/offers'
import type { InstalledMod } from '@/modules/mods/types'
import { exploreSection } from '@/stores/mods/catalog'
import ModPagedItems from './ModPagedItems.vue'
import { usePagedContent } from './usePagedContent'

const props = defineProps<{ mod: InstalledMod, opened: Pick<ModSection, 'id' | 'title' | 'type'> }>()
const { t } = useI18n()
const router = useRouter()

const content = usePagedContent<ModItems>({
  key: () => `${props.opened.id}|${contentOwnerOf(props.mod)}`,
  load: page => exploreSection(props.mod.manifest.id, props.opened.id, props.opened.type, page),
  join: joinItems, size: countItems,
})
</script>

<template>
  <div class="detail-view">
    <header class="detail-header" data-tauri-drag-region>
      <button type="button" class="back-btn" :aria-label="t('common.back')" @click="router.back()">
        <span class="material-symbols-rounded">arrow_back</span>
      </button>
    </header>
    <h1 class="hero-title mod-section-name">{{ opened.title }}</h1>
    <ModPagedItems :content="content" :reset-key="opened.id" />
  </div>
</template>

<style scoped lang="scss">
@use '@/styles/detail-view.scss' as *;

.detail-view { --server-selection-top: calc(var(--titlebar-height, 48px) + 4px); }
.mod-section-name { margin-top: 8px; margin-bottom: 20px; }
</style>
