<script setup lang="ts">
// 模组正在做的一件事。点取消以后由模组自己收尾
import { useI18n } from 'vue-i18n'
import ModButton from '@/components/mods/manage/ModButton.vue'
import type { ModProgressStep } from '@/modules/mods/dialog/model'
import type { OpenProgress } from '@/stores/mods/screen/dialogs'
import ModDialogFrame from './ModDialogFrame.vue'
import ModDialogIcon from './ModDialogIcon.vue'

defineProps<{ open: OpenProgress, step: ModProgressStep }>()
const { t } = useI18n()
</script>

<template>
  <ModDialogFrame :title="open.progress.title" :from="t('mods.dialog_from', [open.mod.manifest.name])" modal @close="open.cancel()">
    <template #icon><ModDialogIcon v-if="open.progress.icon" :icon="open.progress.icon" :mod="open.mod" /></template>
    <p v-if="step.message" class="message" aria-live="polite">{{ step.message }}</p>
    <div class="track" role="progressbar" aria-valuemin="0" aria-valuemax="100" :aria-valuenow="step.value == null ? undefined : Math.trunc(step.value * 100)" :aria-label="open.progress.title">
      <div class="fill" :class="{ unknown: step.value == null }" :style="step.value == null ? undefined : { transform: `scaleX(${step.value})` }" />
    </div>
    <p v-if="step.value != null" class="percent">{{ t('mods.progress_percent', [Math.trunc(step.value * 100)]) }}</p>
    <template #actions><ModButton @click="open.cancel()">{{ open.progress.cancel || t('common.cancel') }}</ModButton></template>
  </ModDialogFrame>
</template>

<style scoped lang="scss">
.message { margin: 0 0 12px; white-space: pre-line; overflow-wrap: anywhere; }
.track { height: 8px; border-radius: 4px; background: color-mix(in srgb, var(--md-on-surface) 8%, transparent); overflow: hidden; }
.fill { width: 100%; height: 100%; border-radius: 4px; background: var(--md-primary); transform-origin: left; transition: transform 240ms var(--ease-standard); }
.unknown { width: 40%; animation: mod-progress-slide 1.4s ease-in-out infinite; }
.percent { margin: 6px 0 0; font-size: var(--fs-12); font-variant-numeric: tabular-nums; text-align: right; }

@keyframes mod-progress-slide {
  from { transform: translateX(-100%); }
  to { transform: translateX(250%); }
}
</style>
