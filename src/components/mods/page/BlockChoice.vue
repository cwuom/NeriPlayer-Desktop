<script setup lang="ts">
// 几选一的标签和筛选用的小按钮。标签少而短时是分段选择，多了变成一排能滚的小按钮
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import ModIconView from '@/components/mods/ModIconView.vue'
import SegmentedControl from '@/components/ui/SegmentedControl.vue'
import type { ChipsBlock, PageOption, PagerBlock, TabsBlock } from '@/modules/mods/page/model'
import { isPicked, shownOf, toggledChips } from '@/modules/mods/page/values'
import { usePageScene } from './scene'

const props = defineProps<{ block: TabsBlock | ChipsBlock | PagerBlock }>()
const { t } = useI18n()
const { page } = usePageScene()

const options = computed(() => (props.block.type === 'pager' ? props.block.pages.map(one => one.option) : props.block.options))
const isOn = (option: PageOption) =>
  (props.block.type === 'chips' ? isPicked(props.block, option) : shownOf(props.block) === option.value)
const [MOST_SEGMENTS, MOST_CHARS] = [4, 28]
const segmented = computed(() => props.block.type !== 'chips' && options.value.length > 1 && options.value.length <= MOST_SEGMENTS
  && options.value.reduce((sum, option) => sum + option.title.length, 0) <= MOST_CHARS && options.value.every(option => !option.icon))
const segments = computed(() => options.value.map((option, index) => ({ value: String(index), label: option.title })))
const active = computed(() => String(Math.max(0, options.value.findIndex(isOn))))

function choose(option: PageOption) {
  const { block } = props
  if (block.type === 'chips') page.change(block.key, toggledChips(block, option))
  else if (!isOn(option)) page.change(block.key, option.value)
}
</script>

<template>
  <SegmentedControl v-if="segmented" :model-value="active" :options="segments" :label="t('mods.pages_title')" @update:model-value="index => choose(options[Number(index)])" />
  <div v-else class="page-chips" :class="{ wrap: block.type === 'chips' && block.wrap }" :role="block.type === 'chips' && block.multiple ? 'group' : 'radiogroup'">
    <button
      v-for="option in options"
      :key="String(option.value)"
      type="button"
      class="chip"
      :class="{ on: isOn(option) }"
      :role="block.type === 'chips' && block.multiple ? 'checkbox' : 'radio'"
      :aria-checked="isOn(option)"
      @click="choose(option)"
    >
      <ModIconView v-if="option.icon" :icon="option.icon" :selected="isOn(option)" :size="17" />
      {{ option.title }}
    </button>
  </div>
</template>

<style scoped lang="scss">
.page-chips {
  display: flex;
  gap: 8px;
  margin-inline: calc(-1 * var(--page-inset, 0px));
  padding: 2px var(--page-inset, 0px);
  overflow-x: auto;
  scrollbar-width: none;

  &::-webkit-scrollbar { display: none; }
  &.wrap { flex-wrap: wrap; overflow: visible; }
}

.chip {
  display: inline-flex;
  align-items: center;
  flex-shrink: 0;
  gap: 6px;
  max-width: 100%;
  min-height: 34px;
  padding: 0 15px;
  border: 0;
  border-radius: var(--radius-full);
  background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
  color: var(--page-ink);
  font-family: inherit;
  font-size: var(--fs-13);
  font-weight: 550;
  white-space: nowrap;
  cursor: pointer;
  transition: background var(--duration-short), color var(--duration-short);

  &:hover { background: color-mix(in srgb, var(--md-on-surface) 10%, transparent); }
  &.on { background: var(--md-primary); color: var(--md-on-primary); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 2px; }
}
</style>
