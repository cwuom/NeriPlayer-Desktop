<script setup lang="ts">
// 详情页最下面的那些：更新、主页、源码、日志、保存的数据、导出和卸载
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { modStorageSize } from '@/modules/mods/api'
import type { InstalledMod } from '@/modules/mods/types'
import { useModManageStore } from '@/stores/mods/manage'
import { formatStorageSize } from '@/utils/storage'
import ModButton from './ModButton.vue'
import ModCard from './ModCard.vue'
import ModLogsDialog from './ModLogsDialog.vue'
import ModSectionTitle from './ModSectionTitle.vue'
import ModSourceDialog from './ModSourceDialog.vue'

const props = defineProps<{ mod: InstalledMod }>()
const emit = defineEmits<{ link: [url: string] }>()
const { t } = useI18n()
const manage = useModManageStore()

const id = props.mod.manifest.id
const logs = ref(false)
const source = ref(false)
const asking = ref<'uninstall' | 'storage' | null>(null)
/** 关窗口的动画里问的还是原来那句 */
const asked = ref<'uninstall' | 'storage'>('uninstall')
const bytes = ref(0)

const script = computed(() => props.mod.manifest.kind === 'lx')
const removal = computed(() => (script.value ? t('mods.script_remove') : t('mods.uninstall')))
const storageDesc = computed(() =>
  (bytes.value ? t('mods.storage_desc', [formatStorageSize(bytes.value)]) : t('mods.storage_empty')))
const question = computed(() => {
  const name = props.mod.manifest.name
  return asked.value === 'storage'
    ? { title: t('mods.storage_clear_title', [name]), text: t('mods.storage_clear_message'), confirm: t('common.clear') }
    : { title: t('mods.uninstall_title', [name]), text: t('mods.uninstall_message'), confirm: removal.value }
})

async function measure() {
  await manage.attempt(async () => { bytes.value = await modStorageSize(id) })
}
void measure()
watch(asking, (what) => { if (what) asked.value = what })

async function confirm() {
  const what = asking.value
  asking.value = null
  if (what === 'uninstall') await manage.uninstall(props.mod)
  else if (what === 'storage' && await manage.clearStorage(id)) await measure()
}
</script>

<template>
  <ModSectionTitle :title="t('mods.section_more')" />
  <ModCard v-if="mod.updateNotice" :title="t('mods.update_available')" :desc="mod.updateNotice.log" icon="new_releases">
    <div v-if="mod.updateNotice.url" class="mod-link">{{ mod.updateNotice.url }}</div>
    <template v-if="mod.updateNotice.url" #trailing>
      <ModButton strong :disabled="manage.busy" @click="emit('link', mod.updateNotice.url)">{{ t('mods.action_update') }}</ModButton>
      <ModButton @click="manage.openPage(mod.updateNotice.url)">{{ t('common.open_in_browser') }}</ModButton>
    </template>
  </ModCard>
  <ModCard v-if="mod.manifest.updateUrl" :title="t('mods.check_update')" :desc="mod.manifest.updateUrl" icon="update" clickable :disabled="manage.busy" @open="manage.checkUpdate(mod)" />
  <ModCard v-if="mod.manifest.homepage" :title="t('mods.homepage')" :desc="mod.manifest.homepage" icon="public" clickable @open="manage.openPage(mod.manifest.homepage)">
    <template #trailing><span class="material-symbols-rounded mod-outward" aria-hidden="true">open_in_new</span></template>
  </ModCard>
  <ModCard :title="t('mods.logs')" :desc="t('mods.logs_desc')" icon="receipt_long" clickable @open="logs = true" />
  <ModCard :title="t('mods.source_code')" :desc="t('mods.source_code_desc')" icon="code" clickable @open="source = true" />
  <ModCard :title="t('mods.pack_export')" :desc="t('mods.pack_export_desc')" icon="ios_share" clickable @open="manage.exportTo(id)" />
  <ModCard :title="t('mods.storage')" :desc="storageDesc" icon="database">
    <template v-if="bytes" #trailing><ModButton @click="asking = 'storage'">{{ t('common.clear') }}</ModButton></template>
  </ModCard>
  <ModCard v-if="!mod.bundled" :title="removal" icon="delete" warning danger clickable :disabled="manage.busy" @open="asking = 'uninstall'" />

  <ModLogsDialog v-model="logs" :mod-id="id" :name="mod.manifest.name" />
  <ModSourceDialog v-model="source" :mod="mod" />
  <M3Dialog
    :open="!!asking"
    :title="question.title"
    :confirm-text="question.confirm"
    icon="delete"
    confirm-danger
    @update:open="asking = null"
    @confirm="confirm"
  >{{ question.text }}</M3Dialog>
</template>

<style scoped>
.mod-link {
  margin-top: 4px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-11);
  overflow-wrap: anywhere;
}

.mod-outward { font-size: 18px; color: var(--md-on-surface-variant); pointer-events: none; }
</style>
