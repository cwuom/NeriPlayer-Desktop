<script setup lang="ts">
// 一份会翻页的内容，下面接着“正在取”“没取到”和“什么也没有”
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { countItems, NO_ITEMS, type ModItems } from '@/modules/mods/source/collections'
import ModItemsView from './ModItemsView.vue'
import ModListFooter from './ModListFooter.vue'
import type { PagedContent } from './usePagedContent'

const props = defineProps<{ content: PagedContent<ModItems>, resetKey: string }>()
const { t } = useI18n()
const items = computed(() => props.content.value.value ?? NO_ITEMS)
</script>

<template>
  <div>
    <ModItemsView :items="items" :reset-key="resetKey" />
    <ModListFooter
      :loading="content.loading.value"
      :error="content.error.value"
      :has-more="content.hasMore.value"
      :has-content="countItems(items) > 0"
      :empty="t('mods.browse_empty')"
      @more="content.more()"
      @retry="content.retry()"
    />
  </div>
</template>
