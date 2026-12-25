<script setup lang="ts">
// 要不要把收藏和听过的歌告诉平台。默认都关着，平台不支持或者没登录时不出现
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import ModCard from '@/components/mods/manage/ModCard.vue'
import ModSwitch from '@/components/mods/manage/ModSwitch.vue'
import { offeredSyncs, type ModSync } from '@/modules/mods/source/syncs'
import type { InstalledMod } from '@/modules/mods/types'
import { useModManageStore } from '@/stores/mods/manage'

const props = defineProps<{ mod: InstalledMod }>()
const { t } = useI18n()
const manage = useModManageStore()

const LOOKS: Record<ModSync, { title: string, about: string, icon: string }> = {
  likes: { title: 'mods.sync_likes', about: 'mods.sync_likes_about', icon: 'favorite' },
  plays: { title: 'mods.sync_plays', about: 'mods.sync_plays_about', icon: 'history' },
}
const rows = computed(() => offeredSyncs(props.mod).map(sync => ({ sync, ...LOOKS[sync] })))
</script>

<template>
  <ModCard v-for="{ sync, title, about, icon } in rows" :key="sync" :title="t(title)" :desc="t(about)" :icon="icon">
    <template #trailing>
      <ModSwitch :checked="mod.synced.includes(sync)" :label="t(title)" :apply="on => manage.setSynced(mod.manifest.id, sync, on)" />
    </template>
  </ModCard>
</template>
