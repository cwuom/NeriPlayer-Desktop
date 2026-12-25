<script setup lang="ts">
import ModIconView from '@/components/mods/ModIconView.vue'
import ModAvatar from '@/components/mods/manage/ModAvatar.vue'
import type { ModDialogIcon } from '@/modules/mods/dialog/model'
import type { InstalledMod } from '@/modules/mods/types'

/** `own` 是模组自己的图标 */
defineProps<{ icon: ModDialogIcon, mod: InstalledMod | null }>()
</script>

<template>
  <ModAvatar v-if="icon === 'own' && mod" :manifest="mod.manifest" :size="38" />
  <span v-else-if="icon !== 'own'" class="mod-dialog-icon"><ModIconView :icon="icon" :size="21" /></span>
</template>

<style scoped>
.mod-dialog-icon {
  display: grid;
  place-items: center;
  flex-shrink: 0;
  width: 38px;
  height: 38px;
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--md-primary) 14%, transparent);
  color: var(--md-primary);
}
</style>
