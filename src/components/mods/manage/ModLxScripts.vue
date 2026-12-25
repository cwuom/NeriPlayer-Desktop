<script setup lang="ts">
// “洛雪音源”管着导入的脚本。它们各有开关和详情，关掉这个模组就全都不运行
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { lxScripts } from '@/modules/mods/manage/overview'
import type { InstalledMod } from '@/modules/mods/types'
import { useModsStore } from '@/stores/mods'
import { useModManageStore } from '@/stores/mods/manage'
import ModCard from './ModCard.vue'
import ModListRow from './ModListRow.vue'
import ModSectionTitle from './ModSectionTitle.vue'
import ModSwitch from './ModSwitch.vue'

defineProps<{ host: InstalledMod }>()
defineEmits<{ link: [] }>()
const { t } = useI18n()
const mods = useModsStore()
const manage = useModManageStore()
const scripts = computed(() => lxScripts(mods.mods))
</script>

<template>
  <ModSectionTitle :title="t('mods.scripts_title')" :note="scripts.length ? '' : t('mods.scripts_empty')" />
  <ModListRow v-for="script in scripts" :key="script.manifest.id" :mod="script" @open="manage.openedId = script.manifest.id" />
  <ModCard :title="t('mods.scripts_file')" icon="upload_file" clickable :disabled="manage.busy" @open="manage.chooseFile()" />
  <ModCard :title="t('mods.scripts_url')" icon="link" clickable :disabled="manage.busy" @open="$emit('link')" />

  <ModSectionTitle :title="t('mods.settings_title')" />
  <ModCard :title="t('mods.lx_always')" :desc="t('mods.lx_always_desc')" icon="swap_horiz">
    <template #trailing>
      <ModSwitch
        :checked="host.lxMode === 'always'"
        :label="t('mods.lx_always')"
        :apply="on => manage.chooseLxMode(on ? 'always' : 'fallback')"
      />
    </template>
  </ModCard>
</template>
