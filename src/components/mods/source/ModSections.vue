<script setup lang="ts">
// 探索页的几个分区：歌竖着排，其余是一排封面。只有一个分区时整页就是它
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import { sectionRoute, type ModSection } from '@/modules/mods/source/collections'
import ModItemsView from './ModItemsView.vue'

defineProps<{ modId: string, sections: readonly ModSection[], resetKey: string, whole: boolean }>()
const { t } = useI18n()
const router = useRouter()
</script>

<template>
  <section v-for="section in sections" :key="section.id" class="mod-section">
    <div v-if="section.title.trim()" class="mod-section-head">
      <h2 class="mod-section-title">{{ section.title }}</h2>
      <button v-if="section.more" type="button" class="mod-section-more" @click="router.push(sectionRoute(modId, section))">
        {{ t('home.more') }}<span class="material-symbols-rounded">chevron_right</span>
      </button>
    </div>
    <ModItemsView :items="section.items" :reset-key="`${resetKey}:${section.id}`" :row="!whole" />
  </section>
</template>

<style scoped lang="scss">
.mod-section + .mod-section { margin-top: 28px; }

.mod-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 12px;
}

.mod-section-title {
  min-width: 0;
  margin: 0;
  overflow: hidden;
  font-size: calc(17px * var(--text-scale));
  font-weight: 700;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.mod-section-more {
  display: inline-flex;
  align-items: center;
  flex-shrink: 0;
  padding: 4px 4px 4px 10px;
  border-radius: var(--radius-full);
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
  transition: background var(--duration-short), color var(--duration-short);

  .material-symbols-rounded { font-size: 18px; }
  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 1px; }
}
</style>
