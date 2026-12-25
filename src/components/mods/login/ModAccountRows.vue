<script setup lang="ts">
// 设置的账号页里，每个能登录的模组音源占一行
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import ModSectionTitle from '@/components/mods/manage/ModSectionTitle.vue'
import { loginSources } from '@/modules/mods/manage/overview'
import { useModsStore } from '@/stores/mods'
import ModAccountCard from './ModAccountCard.vue'
import ModSyncRows from './ModSyncRows.vue'

const { t } = useI18n()
const mods = useModsStore()
const sources = computed(() => loginSources(mods.sources))
</script>

<template>
  <template v-if="sources.length">
    <ModSectionTitle :title="t('mods.page_title')" />
    <template v-for="mod in sources" :key="mod.manifest.id">
      <ModAccountCard :mod="mod" />
      <ModSyncRows :mod="mod" />
    </template>
  </template>
</template>
