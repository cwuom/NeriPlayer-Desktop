<script setup lang="ts">
// 音源给自己的音质起了名字时，可以单独挑一档；没起名字的一直跟着应用的设置
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { qualityChoices, type QualityChoice } from '@/modules/mods/manage/overview'
import type { InstalledMod } from '@/modules/mods/types'
import { useModsStore } from '@/stores/mods'
import { useModManageStore } from '@/stores/mods/manage'
import ModAvatar from './ModAvatar.vue'
import ModCard from './ModCard.vue'
import ModSectionTitle from './ModSectionTitle.vue'

const props = defineProps<{
  /** 设置的下载页里只列下载用的 */
  download?: boolean
  /** 详情页里只列这一个，播放和下载都有 */
  mod?: InstalledMod
}>()
const { t } = useI18n()
const mods = useModsStore()
const manage = useModManageStore()

interface Row extends QualityChoice { title: string, forDownload: boolean }

const rows = computed<Row[]>(() => {
  const { mod, download } = props
  if (!mod) return qualityChoices(mods.sources, download).map(choice => ({ ...choice, title: choice.name, forDownload: download }))
  return [false, true].flatMap(forDownload => qualityChoices([mod], forDownload)
    .map(choice => ({ ...choice, title: t(forDownload ? 'mods.quality_download' : 'mods.quality_play'), forDownload })))
})
const optionsOf = ({ levels }: Row) => [
  { id: '', label: t('mods.quality_follow') },
  ...levels.map(level => ({ id: level.id, label: level.title || t(level.common) })),
]
const detailOf = ({ levels, picked }: Row): string => levels.find(level => level.id === picked)?.detail ?? ''
</script>

<template>
  <ModSectionTitle v-if="mod && rows.length" :title="t('mods.quality_title')" />
  <ModCard v-for="row in rows" :key="`${row.modId} ${row.forDownload}`" :title="row.title" :desc="detailOf(row)">
    <template v-if="!mod" #icon><ModAvatar :manifest="row.manifest" :icon="row.icon" :size="36" /></template>
    <div class="mod-quality" role="radiogroup" :aria-label="row.title">
      <button
        v-for="option in optionsOf(row)"
        :key="option.id"
        type="button"
        role="radio"
        class="m3-chip sm"
        :class="{ active: option.id === row.picked }"
        :aria-checked="option.id === row.picked"
        @click="manage.chooseQuality(row.modId, row.forDownload, option.id)"
      >{{ option.label }}</button>
    </div>
  </ModCard>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.chip;

.mod-quality { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; }
</style>
