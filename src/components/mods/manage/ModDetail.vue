<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import ModAccountCard from '@/components/mods/login/ModAccountCard.vue'
import ModSyncRows from '@/components/mods/login/ModSyncRows.vue'
import { modByline } from '@/modules/mods/manage/looks'
import { homeTakeover, LX_HOST, switchedOn } from '@/modules/mods/manage/overview'
import type { InstalledMod, ModPermissionId } from '@/modules/mods/types'
import { useModsStore } from '@/stores/mods'
import { useModManageStore } from '@/stores/mods/manage'
import ModActions from './ModActions.vue'
import ModAvatar from './ModAvatar.vue'
import ModCard from './ModCard.vue'
import ModHomeOwner from './ModHomeOwner.vue'
import ModLxScripts from './ModLxScripts.vue'
import ModMutedRows from './ModMutedRows.vue'
import ModOwnSettings from './ModOwnSettings.vue'
import ModPageRows from './ModPageRows.vue'
import ModPermissionRows from './ModPermissionRows.vue'
import ModQualityRows from './ModQualityRows.vue'
import ModSwitch from './ModSwitch.vue'

const props = defineProps<{ mod: InstalledMod }>()
const emit = defineEmits<{ back: [], link: [url?: string] }>()
const { t } = useI18n()
const mods = useModsStore()
const manage = useModManageStore()

const id = props.mod.manifest.id
const hosts = computed(() => [...new Set([...props.mod.manifest.networkHosts, ...props.mod.serverHosts])])
const wantsHome = computed(() => homeTakeover(mods.mods).asking.some(mod => mod.manifest.id === id))
/** 总开关关着的脚本，自己的开关开着也不运行 */
const stoppedBy = computed(() => {
  const { mod } = props
  const host = mod.manifest.kind === 'lx' && switchedOn(mod) && !mod.running ? mods.find(LX_HOST) : null
  return host && !switchedOn(host) ? host.manifest.name : ''
})
const grant = (permission: ModPermissionId, on: boolean) => manage.setGranted(id, permission, on)
</script>

<template>
  <button type="button" class="mod-back" @click="emit('back')">
    <span class="material-symbols-rounded" aria-hidden="true">arrow_back</span>{{ t('common.back') }}
  </button>

  <ModCard :title="mod.manifest.name" :desc="modByline(mod.manifest, t('mods.kind_lx'))">
    <template #icon><ModAvatar :manifest="mod.manifest" :size="48" /></template>
    <template #trailing>
      <ModSwitch :checked="switchedOn(mod)" :label="mod.manifest.name" :apply="on => manage.setEnabled(id, on)" />
    </template>
  </ModCard>
  <p v-if="mod.halt" class="mod-about warning">{{ t('mods.halted_message', [mod.haltMessage]) }}</p>
  <p v-if="stoppedBy" class="mod-about warning">{{ t('mods.not_running_host', [stoppedBy]) }}</p>
  <p v-if="mod.manifest.description" class="mod-about">{{ mod.manifest.description }}</p>

  <ModLxScripts v-if="id === LX_HOST" :host="mod" @link="emit('link')" />
  <ModAccountCard v-if="mod.contributions.source?.login" :mod="mod" class="mod-detail-gap" />
  <ModSyncRows :mod="mod" />
  <ModOwnSettings :mod="mod" :title="t('mods.settings_title')" />
  <ModPageRows :mod="mod" />
  <ModHomeOwner v-if="wantsHome" />
  <ModQualityRows :mod="mod" />
  <ModPermissionRows :manifest="mod.manifest" :hosts="hosts" :granted="mod.grants" :apply="grant" />
  <ModMutedRows :mod="mod" />
  <ModActions :mod="mod" @link="url => emit('link', url)" />
</template>

<style scoped>
.mod-back {
  display: inline-flex;
  align-items: center;
  margin: 0 0 12px -8px;
  padding: 6px 14px 6px 8px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--md-on-surface-variant);
  font-family: inherit;
  font-size: var(--fs-13);
  font-weight: 600;
  cursor: pointer;
}

.mod-back:hover { background: color-mix(in srgb, var(--md-on-surface) 6%, transparent); }
.mod-back:focus-visible { outline: 2px solid var(--md-primary); }
.mod-back .material-symbols-rounded { margin-right: 6px; font-size: 20px; }

.mod-about {
  margin: 10px 6px 0;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
  line-height: 1.6;
  overflow-wrap: anywhere;
  user-select: text;
}

.mod-about.warning { color: var(--md-error); }
.mod-detail-gap { margin-top: 20px; }
</style>
