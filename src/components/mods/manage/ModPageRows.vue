<script setup lang="ts">
// 模组自己的页面。没有做成按钮、标签或卡片的，只有从这里才打得开
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import ModIconView from '@/components/mods/ModIconView.vue'
import { pageTarget } from '@/modules/mods/page/reader'
import { listedPages } from '@/modules/mods/places/bars'
import type { InstalledMod } from '@/modules/mods/types'
import { openModTarget } from '@/stores/mods/screen/navigation'
import ModCard from './ModCard.vue'
import ModSectionTitle from './ModSectionTitle.vue'

const props = defineProps<{ mod: InstalledMod }>()
const { t } = useI18n()
const pages = computed(() => listedPages(props.mod))
</script>

<template>
  <template v-if="pages.length">
    <ModSectionTitle :title="t('mods.pages_title')" />
    <ModCard
      v-for="page in pages"
      :key="page.id"
      :title="page.title"
      :desc="page.description"
      icon="web_asset"
      clickable
      @open="openModTarget(mod.manifest.id, pageTarget(page.id))"
    >
      <template v-if="page.icon" #icon>
        <span class="mod-page-icon"><ModIconView :icon="page.icon" :size="20" /></span>
      </template>
    </ModCard>
  </template>
</template>

<style scoped>
/* 和没有写图标的那几行一样有底色 */
.mod-page-icon {
  display: grid;
  place-items: center;
  width: 36px;
  height: 36px;
  border-radius: var(--radius-sm);
  background: var(--md-surface-container-high);
}
</style>
