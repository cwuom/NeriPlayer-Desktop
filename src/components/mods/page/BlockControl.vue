<script setup lang="ts">
// 开关、下拉和滑块。滑块松手以后才告诉脚本
import { computed, ref } from 'vue'
import ModIconView from '@/components/mods/ModIconView.vue'
import CustomSelect from '@/components/ui/CustomSelect.vue'
import { sliderStep, sliderValue } from '@/modules/mods/manage/settingForm'
import type { PageValue, SelectBlock, SliderBlock, SwitchBlock } from '@/modules/mods/page/model'
import { sliderPosition } from '@/modules/mods/page/values'

const props = defineProps<{ block: SwitchBlock | SelectBlock | SliderBlock }>()
const emit = defineEmits<{ change: [value: PageValue] }>()

const icon = computed(() => (props.block.type === 'slider' ? null : props.block.icon))
const options = computed(() => (props.block.type === 'select'
  ? props.block.options.map((option, index) => ({ value: String(index), label: option.title })) : []))
const chosen = computed(() => {
  const { block } = props
  return block.type === 'select' ? String(block.options.findIndex(option => option.value === block.value)) : ''
})

/** 正在拖的时候显示的位置 */
const dragged = ref<number | null>(null)
const rangeOf = (block: SliderBlock) => ({ ...block, description: '', options: [], type: 'slider' as const })
const position = computed(() => (props.block.type === 'slider' ? dragged.value ?? sliderPosition(props.block) : 0))
const stepped = (event: Event) =>
  (props.block.type === 'slider' ? sliderValue(rangeOf(props.block), Number((event.target as HTMLInputElement).value)) : 0)

function release(event: Event) {
  emit('change', stepped(event))
  dragged.value = null
}

function flip(event: Event) {
  emit('change', (event.target as HTMLInputElement).checked)
}
</script>

<template>
  <div class="page-control" :class="[block.type, { disabled: !block.enabled }]">
    <ModIconView v-if="icon" class="mark" :icon="icon" :size="22" />
    <span class="words">
      <span class="title">{{ block.title }}</span>
      <span v-if="block.detail" class="detail">{{ block.detail }}</span>
    </span>
    <label v-if="block.type === 'switch'" class="m3-switch">
      <input type="checkbox" role="switch" :checked="block.value === true" :disabled="!block.enabled" :aria-label="block.title" @change="flip" />
      <span class="track"><span class="thumb" /></span>
    </label>
    <CustomSelect
      v-else-if="block.type === 'select'"
      class="select"
      :model-value="chosen"
      :selected-label="block.options[Number(chosen)]?.title ?? ''"
      :options="options"
      :label="block.title"
      :disabled="!block.enabled"
      @update:model-value="index => block.type === 'select' && emit('change', block.options[Number(index)].value)"
    />
    <template v-else>
      <span class="reading">{{ position }}{{ block.unit }}</span>
      <input
        type="range"
        class="m3-slider"
        :min="block.min"
        :max="block.max"
        :step="sliderStep(rangeOf(block))"
        :value="position"
        :disabled="!block.enabled"
        :aria-label="block.title"
        :aria-valuetext="`${position}${block.unit}`"
        @input="dragged = stepped($event)"
        @change="release"
      />
    </template>
  </div>
</template>

<style scoped lang="scss">
.page-control { display: flex; align-items: center; gap: 12px; min-height: 52px; padding: 9px 16px; }
.slider { flex-wrap: wrap; }
.disabled { opacity: 0.45; }
.mark { color: var(--page-ink-soft); }
.words { display: flex; flex: 1; flex-direction: column; min-width: 0; }
.title { font-size: var(--fs-14); line-height: 1.4; overflow-wrap: anywhere; }
.detail { color: var(--page-ink-soft); font-size: var(--fs-12); line-height: 1.45; overflow-wrap: anywhere; }
.reading { color: var(--page-ink-soft); font-size: var(--fs-13); font-variant-numeric: tabular-nums; }
.slider .m3-slider { flex: 1 0 100%; min-width: 0; }
.select { flex: 0 1 220px; min-width: 120px; }
</style>
