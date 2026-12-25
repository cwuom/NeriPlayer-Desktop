<script setup lang="ts">
// 首页现在归谁。整个换成模组的页面以后，下面平时的首页设置还看得到，但暂时用不上
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { homeTakeover } from '@/modules/mods/manage/overview'
import { useModsStore } from '@/stores/mods'
import { useModManageStore } from '@/stores/mods/manage'
import ModAvatar from './ModAvatar.vue'
import ModCard from './ModCard.vue'
import ModOwnSettings from './ModOwnSettings.vue'
import ModSectionTitle from './ModSectionTitle.vue'

defineProps<{ withSettings?: boolean }>()
const { t } = useI18n()
const mods = useModsStore()
const manage = useModManageStore()
const home = computed(() => homeTakeover(mods.mods))
const ownerId = computed(() => home.value.owner?.manifest.id ?? null)
</script>

<template>
  <template v-if="home.asking.length">
    <ModSectionTitle :title="t('mods.home_title')" :note="t(home.explanation, [home.owner?.manifest.name ?? ''])" />
    <div v-if="home.pickable" class="mod-home-rows" role="radiogroup" :aria-label="t('mods.home_title')">
      <ModCard
        v-for="mod in home.asking"
        :key="mod.manifest.id"
        :title="mod.manifest.name"
        :desc="mod.manifest.description"
        :lines="1"
        clickable
        @open="manage.chooseHome(mod.manifest.id)"
      >
        <template #icon><ModAvatar :manifest="mod.manifest" :size="36" /></template>
        <template #trailing>
          <span v-if="mod.manifest.id === ownerId" class="material-symbols-rounded picked" role="img" :aria-label="t('mods.home_from', [mod.manifest.name])">check_circle</span>
        </template>
      </ModCard>
    </div>
    <ModCard v-if="home.owner" :title="t('mods.home_own')" icon="undo" clickable @open="manage.chooseHome(null)" />
    <ModOwnSettings
      v-if="withSettings && home.owner"
      :key="home.owner.manifest.id"
      :mod="home.owner"
      :title="t('mods.home_settings_of', [home.owner.manifest.name])"
    />
  </template>
  <div v-if="$slots.default && home.replaced" class="mod-home-idle" inert aria-disabled="true"><slot /></div>
  <slot v-else />
</template>

<style scoped>
.mod-home-rows { margin-bottom: 8px; }
.picked { color: var(--md-primary); font-size: 22px; }
.mod-home-idle { margin-top: 20px; opacity: 0.5; pointer-events: none; }
</style>
