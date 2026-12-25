<script setup lang="ts">
// 贴进搜索框的模组平台链接：认出来的是一首歌就能直接放，是歌单、专辑或歌手就能打开
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { NO_ITEMS } from '@/modules/mods/source/collections'
import ServerCardGrid from '@/components/server/ServerCardGrid.vue'
import { openLink, songsOnly, type ModLinked } from '@/stores/mods/catalog'
import ModItemsView from './ModItemsView.vue'
import ModListFooter from './ModListFooter.vue'
import { targetCard } from './modCards'
import { usePagedContent } from './usePagedContent'

const props = defineProps<{ url: string }>()
const { t } = useI18n()

const { value: linked, loading, error, retry } = usePagedContent<ModLinked | null>({
  key: () => props.url,
  load: async () => ({ value: await openLink(props.url), hasMore: false }),
  join: (_, next) => next,
  size: () => 1,
})
const items = computed(() => (linked.value && 'song' in linked.value ? songsOnly([linked.value.song]) : NO_ITEMS))
const cards = computed(() => (linked.value && 'target' in linked.value ? [targetCard(linked.value.target, t)] : []))
</script>

<template>
  <div>
    <ServerCardGrid v-if="cards.length" :cards="cards" :reset-key="url" />
    <ModItemsView v-else :items="items" :reset-key="url" />
    <ModListFooter
      :loading="loading"
      :error="error"
      :has-more="false"
      :has-content="!!linked"
      :empty="t('explore.link_not_found_title')"
      empty-icon="link_off"
      @retry="retry"
    />
  </div>
</template>
