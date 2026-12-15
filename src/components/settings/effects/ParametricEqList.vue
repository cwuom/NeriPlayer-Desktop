<script setup lang="ts">
import { useI18n } from 'vue-i18n'
import CustomSelect from '@/components/ui/CustomSelect.vue'
import EditableRangeValue from '@/components/ui/EditableRangeValue.vue'
import type { ParametricEqBand, ParametricEqBandType } from '@/modules/audioEffects/model'

/**
 * 参数均衡器的滤波器表：每个滤波器一行（启用、类型、频率、增益、Q、删除）。
 * 原来每个滤波器是一张带三根滑条的大卡片，10 个滤波器要滚好几屏，也看不到上方的频响曲线。
 * 数值点开直接输入，输入框是 number 类型，方向键按步进微调。
 */
defineProps<{ bands: ParametricEqBand[] }>()
const emit = defineEmits<{ change: [index: number, patch: Partial<ParametricEqBand>], remove: [index: number] }>()
const { t } = useI18n()

const TYPES: ParametricEqBandType[] = ['peak', 'low_shelf', 'high_shelf', 'low_pass', 'high_pass', 'notch', 'band_pass']
const GAIN_TYPES = new Set<ParametricEqBandType>(['peak', 'low_shelf', 'high_shelf'])

const typeOptions = () => TYPES.map(type => ({ value: type, label: t(`dsp.filters.${type}`) }))
const formatHz = (value: number) => `${Number(value.toFixed(1))} Hz`
const formatGain = (value: number) => `${value > 0 ? '+' : ''}${Number(value.toFixed(1))} dB`
const formatQ = (value: number) => String(Number(value.toFixed(3)))
</script>

<template>
  <div class="peq-list" role="list" :aria-label="t('dsp.parametric_eq')">
    <div class="peq-columns" aria-hidden="true">
      <span>#</span><span>{{ t('dsp.filter_type') }}</span><span>{{ t('dsp.peq_frequency') }}</span>
      <span>{{ t('dsp.peq_gain') }}</span><span>Q</span><span></span>
    </div>
    <div v-for="(band, index) in bands" :key="index" class="peq-row" :class="{ off: !band.enabled }" role="listitem">
      <label class="peq-index" :title="t('dsp.filter_enabled', { number: index + 1 })">
        <input type="checkbox" :checked="band.enabled" :aria-label="t('dsp.filter_enabled', { number: index + 1 })"
          @change="emit('change', index, { enabled: ($event.target as HTMLInputElement).checked })" />
        <span>{{ index + 1 }}</span>
      </label>
      <CustomSelect class="peq-type" :model-value="band.type" :options="typeOptions()" :label="t('dsp.filter_type')"
        @update:model-value="emit('change', index, { type: $event as ParametricEqBandType })" />
      <div class="peq-field peq-freq">
        <span class="peq-field-label" aria-hidden="true">{{ t('dsp.peq_frequency') }}</span>
        <EditableRangeValue :model-value="band.frequencyHz" :min="20" :max="20000" :step="1" input-suffix="Hz"
          :display-value="formatHz(band.frequencyHz)" :aria-label="t('dsp.filter_frequency', { number: index + 1 })"
          @update:model-value="emit('change', index, { frequencyHz: $event })" />
      </div>
      <div class="peq-field peq-gain">
        <span class="peq-field-label" aria-hidden="true">{{ t('dsp.peq_gain') }}</span>
        <EditableRangeValue v-if="GAIN_TYPES.has(band.type)" :model-value="band.gainDb" :min="-30" :max="24" :step="0.1"
          input-suffix="dB" :display-value="formatGain(band.gainDb)" :aria-label="t('dsp.filter_gain', { number: index + 1 })"
          @update:model-value="emit('change', index, { gainDb: $event })" />
        <span v-else class="peq-none" :title="t('dsp.peq_no_gain')">—</span>
      </div>
      <div class="peq-field peq-q">
        <span class="peq-field-label" aria-hidden="true">Q</span>
        <EditableRangeValue :model-value="band.q" :min="0.1" :max="20" :step="0.001"
          :display-value="formatQ(band.q)" :aria-label="t('dsp.filter_q', { number: index + 1 })"
          @update:model-value="emit('change', index, { q: $event })" />
      </div>
      <button type="button" class="peq-remove" :aria-label="t('dsp.remove_filter', { number: index + 1 })"
        :title="t('dsp.remove_filter', { number: index + 1 })" @click="emit('remove', index)">
        <span class="material-symbols-rounded" aria-hidden="true">delete</span>
      </button>
    </div>
  </div>
</template>

<style scoped lang="scss">
.peq-list {
  /* 一行布局至少要 44 + 128 + 3 × 88 + 36 = 472px 的列、5 × 8 = 40px 的间距和 18px 的左右内边距，
     共 530px；更窄时由下面的容器查询换成两行，两处数值一起改 */
  --peq-columns: 44px minmax(128px, 1.4fr) repeat(3, minmax(88px, 1fr)) 36px;
  /* 不裁剪：数值超范围的提示气泡挂在输入框下方，最后一行的气泡要能越过列表底边。
     抬高一层，气泡盖在下面的「添加滤波器」按钮上；仍低于吸顶的频响曲线（z-index: 2） */
  position: relative;
  z-index: 1;
  display: flex;
  flex-direction: column;
  border-radius: var(--radius-md);
  background: var(--effects-card-bg, var(--md-surface-container-lowest));
  box-shadow: 0 0 0 1px var(--hairline);
  container: peq-list / inline-size;
}
.peq-columns, .peq-row {
  display: grid;
  grid-template-columns: var(--peq-columns);
  align-items: center;
  gap: 8px;
  padding: 0 8px 0 10px;
}
.peq-columns {
  min-height: 32px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-11);
  font-weight: 600;
  letter-spacing: .02em;
}
.peq-row {
  min-height: 48px;
  border-top: 1px solid var(--hairline);
  transition: opacity var(--duration-short) var(--ease-standard);

  &.off > :not(.peq-index):not(.peq-remove) { opacity: .45; }
}
.peq-index {
  display: flex;
  align-items: center;
  gap: 6px;
  color: var(--md-on-surface-variant);
  font-size: var(--fs-12);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  cursor: pointer;

  input { margin: 0; accent-color: var(--md-primary); cursor: pointer; }
}
.peq-type { min-width: 0; }
.peq-field {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;

  :deep(.editable-range-value) { min-width: 0; }
  :deep(.editable-range-display) { font-variant-numeric: tabular-nums; }
}
.peq-field-label { display: none; color: var(--md-on-surface-variant); font-size: var(--fs-11); font-weight: 600; }
.peq-none { padding: 0 10px; color: var(--md-on-surface-variant); }
.peq-remove {
  display: grid;
  place-items: center;
  width: 32px;
  height: 32px;
  border: 0;
  border-radius: var(--radius-full);
  background: transparent;
  color: var(--md-on-surface-variant);
  cursor: pointer;
  transition: background var(--duration-short), color var(--duration-short);

  .material-symbols-rounded { font-size: 18px; }
  &:hover { background: color-mix(in srgb, var(--md-error) 12%, transparent); color: var(--md-error); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 1px; }
}

/* 窄时每个滤波器两行：编号、类型、删除一行，三个数值一行并带上各自的标签。
   断点留在一行布局的最小宽度（530px）之上，避免列宽撑不开时右侧的删除按钮被挤出列表 */
@container peq-list (max-width: 559px) {
  .peq-columns { display: none; }
  .peq-row {
    grid-template-columns: 44px repeat(3, minmax(0, 1fr)) 36px;
    grid-template-areas: 'index type type type remove' '. freq gain q .';
    row-gap: 6px;
    padding-top: 8px;
    padding-bottom: 8px;
  }
  .peq-index { grid-area: index; }
  .peq-type { grid-area: type; }
  .peq-remove { grid-area: remove; }
  .peq-freq { grid-area: freq; }
  .peq-gain { grid-area: gain; }
  .peq-q { grid-area: q; }
  .peq-field { flex-direction: column; align-items: flex-start; gap: 2px; }
  .peq-field-label { display: inline; }
}
</style>
