<script setup lang="ts">
// 用户选过“不再提示”的权限和选项，在这里可以重新让它问
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { mutedWishes, permissionLook } from '@/modules/mods/manage/permissions'
import type { InstalledMod } from '@/modules/mods/types'
import { useModManageStore } from '@/stores/mods/manage'
import ModButton from './ModButton.vue'
import ModCard from './ModCard.vue'
import ModSectionTitle from './ModSectionTitle.vue'

const props = defineProps<{ mod: InstalledMod }>()
const { t } = useI18n()
const manage = useModManageStore()

const rows = computed(() => mutedWishes(props.mod).map(({ key, permission, setting }) => (permission
  ? { key, title: t(permissionLook(permission).title), desc: '', icon: permissionLook(permission).icon }
  : { key, title: setting, desc: t('mods.muted_option'), icon: 'toggle_off' })))
</script>

<template>
  <template v-if="rows.length">
    <ModSectionTitle :title="t('mods.consent_never')" :note="t('mods.muted_note')" />
    <ModCard v-for="row in rows" :key="row.key" :title="row.title" :desc="row.desc" :icon="row.icon">
      <template #trailing>
        <ModButton @click="manage.askAgain(mod.manifest.id, row.key)">{{ t('mods.muted_restore') }}</ModButton>
      </template>
    </ModCard>
  </template>
</template>
