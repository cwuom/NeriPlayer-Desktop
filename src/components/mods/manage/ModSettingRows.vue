<script setup lang="ts">
// 模组声明的设置项，控件由应用来画。滑块松手、文本框离开时才保存，不必每动一下就叫醒模组
import { ref } from 'vue'
import CustomSelect from '@/components/ui/CustomSelect.vue'
import { MAX_CHOICE_CHIPS, MAX_TEXT_CHARS, settingValue, sliderStep, sliderValue } from '@/modules/mods/manage/settingForm'
import type { ModSetting, ModSettings, ModSettingValue } from '@/modules/mods/types'
import ModCard from './ModCard.vue'
import ModSwitch from './ModSwitch.vue'

const props = defineProps<{
  settings: ModSetting[]
  values: ModSettings
  /** 没在运行时按钮点了没有人处理，其余的照样能改 */
  running: boolean
  apply: (key: string, value: ModSettingValue) => Promise<boolean>
}>()
const emit = defineEmits<{ press: [key: string] }>()

/** 正在拖的那个滑块 */
const dragging = ref<{ key: string, value: number } | null>(null)

const valueOf = (setting: ModSetting) => settingValue(setting, props.values)
const slid = (setting: ModSetting): number =>
  dragging.value?.key === setting.key ? dragging.value.value : Number(valueOf(setting))
const headline = (setting: ModSetting): string =>
  setting.type === 'slider' ? `${setting.title}  ${slid(setting)}` : setting.title
const optionsOf = (setting: ModSetting) => setting.options.map(({ value, title }) => ({ value, label: title || value }))
const typed = (event: Event) => (event.target as HTMLInputElement).value

function drag(setting: ModSetting, event: Event) {
  dragging.value = { key: setting.key, value: sliderValue(setting, Number(typed(event))) }
}

async function release(setting: ModSetting, event: Event) {
  const input = event.target as HTMLInputElement
  await props.apply(setting.key, sliderValue(setting, Number(input.value)))
  dragging.value = null
  input.value = String(valueOf(setting))
}

async function write(setting: ModSetting, event: Event) {
  const input = event.target as HTMLInputElement
  if (input.value === valueOf(setting)) return
  if (!await props.apply(setting.key, input.value)) input.value = String(valueOf(setting))
}
</script>

<template>
  <template v-for="setting in settings" :key="setting.key">
    <ModCard
      v-if="setting.type === 'button'"
      :title="setting.title"
      :desc="setting.description"
      clickable
      :disabled="!running"
      @open="emit('press', setting.key)"
    />
    <ModCard v-else :title="headline(setting)" :desc="setting.description" :stacked="setting.type !== 'switch'">
      <template #trailing>
        <ModSwitch
          v-if="setting.type === 'switch'"
          :checked="valueOf(setting) === true"
          :label="setting.title"
          :apply="on => apply(setting.key, on)"
        />
        <template v-else-if="setting.type === 'select'">
          <CustomSelect
            v-if="setting.options.length > MAX_CHOICE_CHIPS"
            class="mod-setting-select"
            :model-value="String(valueOf(setting))"
            :options="optionsOf(setting)"
            :label="setting.title"
            @update:model-value="value => apply(setting.key, value)"
          />
          <div v-else class="mod-setting-chips" role="radiogroup" :aria-label="setting.title">
            <button
              v-for="option in optionsOf(setting)"
              :key="option.value"
              type="button"
              role="radio"
              class="m3-chip sm"
              :class="{ active: option.value === valueOf(setting) }"
              :aria-checked="option.value === valueOf(setting)"
              @click="apply(setting.key, option.value)"
            >{{ option.label }}</button>
          </div>
        </template>
        <input
          v-else-if="setting.type === 'slider'"
          type="range"
          class="m3-slider"
          :min="setting.min"
          :max="setting.max"
          :step="sliderStep(setting)"
          :value="slid(setting)"
          :aria-label="setting.title"
          @input="drag(setting, $event)"
          @change="release(setting, $event)"
        />
        <input
          v-else
          type="text"
          class="mod-setting-text"
          :value="valueOf(setting)"
          :maxlength="MAX_TEXT_CHARS"
          :aria-label="setting.title"
          autocomplete="off"
          spellcheck="false"
          @change="write(setting, $event)"
        />
      </template>
    </ModCard>
  </template>
</template>

<style scoped lang="scss">
@use '@/components/settings/settingsPrimitives.scss' as primitives;

@include primitives.chip;

.mod-setting-chips { display: flex; flex-wrap: wrap; gap: 6px; }
.mod-setting-chips .m3-chip { max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
.mod-setting-select { flex: 1; min-width: 0; }
.m3-slider { flex: 1; min-width: 0; }

.mod-setting-text {
  flex: 1;
  min-width: 0;
  min-height: 36px;
  padding: 4px 12px;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  background: var(--md-surface-container-high);
  color: var(--md-on-surface);
  font-size: var(--fs-13);
  outline: none;

  &:focus { border-color: var(--md-primary); }
}
</style>
