<script setup lang="ts">
// 列表里的一个模组。自带的全是同一个作者，说明比署名有用；用户装的要看得出是谁写的
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { modByline } from '@/modules/mods/manage/looks'
import { switchedOn } from '@/modules/mods/manage/overview'
import { capabilitiesOf, permissionLook } from '@/modules/mods/manage/permissions'
import type { InstalledMod } from '@/modules/mods/types'
import { useModManageStore } from '@/stores/mods/manage'
import ModAvatar from './ModAvatar.vue'
import ModCard from './ModCard.vue'
import ModSwitch from './ModSwitch.vue'
import ModTag from './ModTag.vue'

const props = defineProps<{ mod: InstalledMod }>()
const emit = defineEmits<{ open: [] }>()
const { t } = useI18n()
const manage = useModManageStore()

const desc = computed(() => {
  const { manifest, bundled } = props.mod
  return bundled ? manifest.description : modByline(manifest, t('mods.kind_lx'))
})
const abilities = computed(() => (props.mod.bundled ? [] : capabilitiesOf(props.mod).map(permissionLook)))
</script>

<template>
  <ModCard :title="mod.manifest.name" :desc="desc" :lines="2" clickable @open="emit('open')">
    <template #icon><ModAvatar :manifest="mod.manifest" :size="36" /></template>
    <div v-if="mod.halt" class="mod-row-below"><ModTag warning>{{ t('mods.status_halted') }}</ModTag></div>
    <div v-else-if="abilities.length" class="mod-row-below" :class="{ idle: !mod.running }">
      <span
        v-for="ability in abilities"
        :key="ability.title"
        class="material-symbols-rounded"
        role="img"
        :title="t(ability.title)"
        :aria-label="t(ability.title)"
      >{{ ability.icon }}</span>
    </div>
    <template #trailing>
      <ModSwitch :checked="switchedOn(mod)" :label="mod.manifest.name" :apply="on => manage.setEnabled(mod.manifest.id, on)" />
    </template>
  </ModCard>
</template>

<style scoped>
.mod-row-below {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 6px;
  color: var(--md-on-surface-variant);
}

.mod-row-below.idle { opacity: 0.5; }
.mod-row-below .material-symbols-rounded { position: relative; z-index: 1; font-size: 16px; }
</style>
