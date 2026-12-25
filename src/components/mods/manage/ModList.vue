<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { modGroups, switchedOn } from '@/modules/mods/manage/overview'
import { useModsStore } from '@/stores/mods'
import { useModManageStore } from '@/stores/mods/manage'
import ModButton from './ModButton.vue'
import ModCard from './ModCard.vue'
import ModListRow from './ModListRow.vue'
import ModSectionTitle from './ModSectionTitle.vue'

defineEmits<{ link: [], paste: [] }>()

const DOCUMENTATION = 'https://github.com/cwuom/NeriPlayer/tree/master/docs/mod'

const { t } = useI18n()
const mods = useModsStore()
const manage = useModManageStore()
const groups = computed(() => modGroups(mods.mods))
const anyOn = computed(() => mods.mods.some(switchedOn))
const confirming = ref(false)

function disableAll() {
  confirming.value = false
  void manage.disableAll()
}
</script>

<template>
  <ModSectionTitle :title="t('mods.section_installed')" :note="groups.installed.length ? '' : t('mods.list_empty')" />
  <ModListRow v-for="mod in groups.installed" :key="mod.manifest.id" :mod="mod" @open="manage.openedId = mod.manifest.id" />

  <ModSectionTitle :title="t('mods.section_add')" />
  <ModCard :title="t('mods.install_file')" :desc="t('mods.install_file_desc')" icon="upload_file">
    <template #trailing><ModButton :disabled="manage.busy" @click="manage.chooseFile()">{{ t('mods.install_choose') }}</ModButton></template>
  </ModCard>
  <ModCard :title="t('mods.install_url')" :desc="t('mods.install_url_desc')" icon="link">
    <template #trailing><ModButton :disabled="manage.busy" @click="$emit('link')">{{ t('mods.install_enter') }}</ModButton></template>
  </ModCard>
  <ModCard :title="t('mods.create_paste')" :desc="t('mods.install_text_desc')" icon="content_paste">
    <template #trailing><ModButton :disabled="manage.busy" @click="$emit('paste')">{{ t('mods.install_paste') }}</ModButton></template>
  </ModCard>

  <template v-if="groups.bundled.length">
    <ModSectionTitle :title="t('mods.section_bundled')" />
    <ModListRow v-for="mod in groups.bundled" :key="mod.manifest.id" :mod="mod" @open="manage.openedId = mod.manifest.id" />
  </template>

  <ModSectionTitle :title="t('mods.section_more')" />
  <ModCard :title="t('mods.disable_all')" :desc="t('mods.disable_all_desc')" icon="power_settings_new" clickable :disabled="!anyOn" @open="confirming = true" />
  <ModCard :title="t('mods.documentation')" :desc="t('mods.documentation_desc')" icon="menu_book" clickable @open="manage.openPage(DOCUMENTATION)">
    <div class="mod-address">{{ DOCUMENTATION }}</div>
  </ModCard>

  <M3Dialog
    v-model:open="confirming"
    :title="t('mods.disable_all')"
    :confirm-text="t('mods.disable_all')"
    icon="power_settings_new"
    @confirm="disableAll"
  >{{ t('mods.disable_all_desc') }}</M3Dialog>
</template>

<style scoped>
.mod-address {
  margin-top: 3px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-11);
  overflow-wrap: anywhere;
}
</style>
