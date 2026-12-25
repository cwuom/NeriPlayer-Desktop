<script setup lang="ts">
// 数字：几个大数字、一组横条，或者一件事做到了哪里
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import ModIconView from '@/components/mods/ModIconView.vue'
import { barFraction, chartNumber, statColumns } from '@/modules/mods/page/chart'
import type { BarsBlock, ProgressBlock, StatsBlock } from '@/modules/mods/page/model'
import { useWidth } from './scene'

const props = defineProps<{ block: StatsBlock | BarsBlock | ProgressBlock }>()
const { t } = useI18n()
const element = ref<HTMLElement | null>(null)
const width = useWidth(element)
const columns = computed(() => (props.block.type === 'stats' ? statColumns(width.value, props.block.items.length) : 1))
const part = (value: number) => ({ transform: `scaleX(${value})` })
</script>

<template>
  <div ref="element" class="page-meters" :class="block.type" :style="{ '--columns': columns }">
    <template v-if="block.type === 'stats'">
      <div v-for="(stat, index) in block.items" :key="index" class="stat">
        <ModIconView v-if="stat.icon" class="mark" :icon="stat.icon" :size="20" />
        <span class="number">{{ stat.value }}</span>
        <span class="name">{{ stat.title }}</span>
        <span v-if="stat.detail" class="more">{{ stat.detail }}</span>
      </div>
    </template>
    <template v-else-if="block.type === 'bars'">
      <div v-for="(bar, index) in block.items" :key="index" class="bar">
        <span class="line"><span class="name">{{ bar.title }}</span><span class="label">{{ bar.label || chartNumber(bar.value) }}</span></span>
        <span class="track"><span class="fill" :style="part(barFraction(block, bar))" /></span>
      </div>
    </template>
    <div
      v-else
      class="bar"
      role="progressbar"
      aria-valuemin="0"
      aria-valuemax="100"
      :aria-valuenow="block.value == null ? undefined : Math.trunc(block.value * 100)"
      :aria-label="block.title || undefined"
    >
      <span v-if="block.title || block.value != null" class="line">
        <span class="name">{{ block.title }}</span>
        <span v-if="block.value != null" class="label">{{ t('mods.progress_percent', [Math.trunc(block.value * 100)]) }}</span>
      </span>
      <span class="track"><span class="fill" :class="{ unknown: block.value == null }" :style="block.value == null ? undefined : part(block.value)" /></span>
      <span v-if="block.detail" class="note">{{ block.detail }}</span>
    </div>
  </div>
</template>

<style scoped lang="scss">
.stats { display: grid; grid-template-columns: repeat(var(--columns), minmax(0, 1fr)); gap: 10px; }

.stat {
  display: flex;
  flex-direction: column;
  min-width: 0;
  padding: 14px 16px;
  border-radius: var(--radius-lg);
  background: var(--page-card, var(--md-surface-container-low));
}

.mark { margin-bottom: 6px; color: var(--md-primary); }
.number { font-size: calc(22px * var(--text-scale, 1)); font-weight: 700; line-height: 1.25; font-variant-numeric: tabular-nums; overflow-wrap: anywhere; }
.stat .name { color: var(--page-ink-soft); font-size: var(--fs-12); overflow-wrap: anywhere; }
.more { margin-top: 2px; color: var(--md-primary); font-size: var(--fs-12); overflow-wrap: anywhere; }

.bars, .progress { display: flex; flex-direction: column; gap: 13px; padding: 14px 16px; }
.bar { min-width: 0; }
.line { display: flex; justify-content: space-between; gap: 12px; margin-bottom: 6px; font-size: var(--fs-13); }
.line .name { min-width: 0; overflow-wrap: anywhere; }
.label { flex-shrink: 0; color: var(--page-ink-soft); font-variant-numeric: tabular-nums; }
.track { display: block; height: 8px; border-radius: 4px; background: color-mix(in srgb, var(--md-on-surface) 8%, transparent); overflow: hidden; }

.fill {
  display: block;
  width: 100%;
  height: 100%;
  border-radius: 4px;
  background: var(--md-primary);
  transform-origin: left;
  transition: transform 320ms var(--ease-standard);
}

.unknown { width: 40%; animation: meter-slide 1.4s ease-in-out infinite; }
.note { display: block; margin-top: 6px; color: var(--page-ink-soft); font-size: var(--fs-12); overflow-wrap: anywhere; }

@keyframes meter-slide {
  from { transform: translateX(-100%); }
  to { transform: translateX(250%); }
}
</style>
