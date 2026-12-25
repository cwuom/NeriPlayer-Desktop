<script setup lang="ts">
// 弹窗中间的选项和控件。连在一起的几行合成一张卡片
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import ModIconView from '@/components/mods/ModIconView.vue'
import BlockControl from '@/components/mods/page/BlockControl.vue'
import {
  canPick, canPickAll, isPickedRow, pickedAll, pickedCount, toggled, type DialogForm, type DialogRow,
} from '@/modules/mods/dialog/form'
import type { ModDialogChoice } from '@/modules/mods/dialog/model'
import type { SelectBlock, SliderBlock, SwitchBlock } from '@/modules/mods/page/model'
import type { ModSetting, ModSettingValue } from '@/modules/mods/types'

const props = defineProps<{ rows: DialogRow[] }>()
const emit = defineEmits<{ answer: [value: unknown] }>()
const form = defineModel<DialogForm>('form', { required: true })
const { t } = useI18n()
const MAX_TEXT = 10_000

/** 和页面里的控件画得一样 */
function blockOf({ key, type, title, description, options, min, max, step }: ModSetting): SwitchBlock | SelectBlock | SliderBlock {
  const shared = { key, title, detail: description, enabled: true, icon: null, onChange: null }
  const value = form.value.answers[key]
  if (type === 'switch') return { ...shared, type, value: value === true }
  if (type === 'slider') return { ...shared, type, value: Number(value), min, max, step, unit: '' }
  return { ...shared, type: 'select', value, options: options.map(option => ({ value: option.value, title: option.title ?? option.value, icon: null })) }
}

function answer(key: string, value: ModSettingValue) {
  form.value = { ...form.value, answers: { ...form.value.answers, [key]: value } }
}

const shownRows = computed(() => {
  const rows = new Map<ModDialogChoice, number[]>()
  props.rows.forEach((row) => { if (row.kind === 'option' && row.choice) rows.set(row.choice, [...rows.get(row.choice) ?? [], row.index]) })
  return rows
})
const allPicked = (choice: ModDialogChoice) => (shownRows.value.get(choice) ?? []).every(index => isPickedRow(form.value, choice, index))

function pickAll(choice: ModDialogChoice) {
  form.value = pickedAll(form.value, choice, shownRows.value.get(choice) ?? [], !allPicked(choice))
}

/** 还差几项，或者已经选了几项 */
function noteOf(choice: ModDialogChoice): string {
  const count = pickedCount(form.value, choice)
  if (!choice.multiple) return ''
  if (count < choice.min) return t('mods.dialog_pick_least', [choice.min])
  return choice.max < choice.options.length ? t('mods.dialog_picked_of', [count, choice.max]) : t('mods.dialog_picked', [count])
}

function press(row: Extract<DialogRow, { kind: 'option' }>) {
  if (!row.choice) emit('answer', row.item.answer)
  else if (canPick(form.value, row.choice, row.index)) form.value = toggled(form.value, row.choice, row.index)
}
const roleOf = (choice: ModDialogChoice | null) => (choice ? choice.multiple ? 'checkbox' : 'radio' : undefined)
const markOf = (choice: ModDialogChoice, index: number) => {
  const on = isPickedRow(form.value, choice, index)
  if (choice.multiple) return on ? 'check_box' : 'check_box_outline_blank'
  return on ? 'radio_button_checked' : 'radio_button_unchecked'
}
</script>

<template>
  <div class="mod-dialog-rows">
    <template v-for="row in rows" :key="row.key">
      <h3 v-if="row.kind === 'heading'" class="heading">{{ row.title }}</h3>
      <div v-else-if="row.kind === 'title'" class="choice">
        <div class="choice-names">
          <strong>{{ row.choice.title }}</strong>
          <span v-if="row.choice.description">{{ row.choice.description }}</span>
          <span v-if="noteOf(row.choice)" class="count" aria-live="polite">{{ noteOf(row.choice) }}</span>
        </div>
        <button v-if="canPickAll(row.choice, shownRows.get(row.choice) ?? [])" type="button" class="all" @click="pickAll(row.choice)">
          {{ allPicked(row.choice) ? t('common.deselect_all') : t('common.select_all') }}
        </button>
      </div>
      <div v-else-if="row.kind === 'control'" class="line" :class="{ first: row.first, last: row.last }">
        <label v-if="row.setting.type === 'text'" class="text">
          <span>{{ row.setting.title }}</span>
          <small v-if="row.setting.description">{{ row.setting.description }}</small>
          <input
            type="text"
            :value="form.answers[row.setting.key]"
            :maxlength="MAX_TEXT"
            autocomplete="off"
            spellcheck="false"
            @input="answer(row.setting.key, ($event.target as HTMLInputElement).value)"
          />
        </label>
        <BlockControl v-else :block="blockOf(row.setting)" @change="value => answer(row.setting.key, value as ModSettingValue)" />
      </div>
      <button
        v-else
        type="button"
        class="line option"
        :class="{ first: row.first, last: row.last }"
        :role="roleOf(row.choice)"
        :aria-checked="row.choice ? isPickedRow(form, row.choice, row.index) : undefined"
        :disabled="row.choice ? !canPick(form, row.choice, row.index) : false"
        @click="press(row)"
      >
        <ModIconView v-if="row.item.icon" class="icon" :icon="row.item.icon" :size="21" />
        <span class="names"><span>{{ row.item.title }}</span><small v-if="row.item.detail">{{ row.item.detail }}</small></span>
        <span v-if="row.choice" class="material-symbols-rounded mark" :class="{ on: isPickedRow(form, row.choice, row.index) }" aria-hidden="true">{{ markOf(row.choice, row.index) }}</span>
      </button>
    </template>
  </div>
</template>

<style scoped lang="scss">
.mod-dialog-rows { color: var(--md-on-surface); line-height: 1.45; }

.heading { margin: 14px 4px 6px; color: var(--md-on-surface-variant); font-size: var(--fs-12); font-weight: 650; overflow-wrap: anywhere; }
.heading:first-child { margin-top: 0; }

.choice { display: flex; align-items: flex-end; justify-content: space-between; gap: 12px; margin: 16px 4px 8px; }
.choice:first-child { margin-top: 0; }
.choice-names { display: flex; flex-direction: column; min-width: 0; overflow-wrap: anywhere; }
.choice-names strong { font-size: var(--fs-14); font-weight: 650; }
.choice-names span { color: var(--md-on-surface-variant); font-size: var(--fs-12); }
.choice-names .count { font-variant-numeric: tabular-nums; }

.all {
  flex-shrink: 0;
  padding: 2px 6px;
  border: 0;
  border-radius: var(--radius-full);
  background: none;
  color: var(--md-primary);
  font: inherit;
  font-size: var(--fs-13);
  font-weight: 600;
  cursor: pointer;
}

.line { position: relative; border-radius: 0; background: var(--page-card); }
.line:not(.first)::before { content: ''; position: absolute; top: 0; right: 0; left: 16px; height: 1px; background: var(--hairline); }
.first { border-top-left-radius: var(--radius-lg); border-top-right-radius: var(--radius-lg); }
.last { border-bottom-left-radius: var(--radius-lg); border-bottom-right-radius: var(--radius-lg); }

.option {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  min-height: 48px;
  padding: 9px 14px 9px 16px;
  border: 0;
  color: inherit;
  font-family: inherit;
  font-size: var(--fs-14);
  text-align: left;
  cursor: pointer;

  &:hover:not(:disabled) { background: color-mix(in srgb, var(--md-on-surface) 9%, transparent); }
  &:disabled { opacity: 0.45; cursor: default; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.names { display: flex; flex: 1; flex-direction: column; min-width: 0; overflow-wrap: anywhere; }
small { color: var(--md-on-surface-variant); font-size: var(--fs-12); }
.icon { color: var(--md-on-surface-variant); }
.mark { flex-shrink: 0; color: var(--md-on-surface-variant); font-size: 22px; }
.mark.on { color: var(--md-primary); }

.text { display: flex; flex-direction: column; padding: 11px 16px; font-size: var(--fs-13); overflow-wrap: anywhere; }

.text input {
  min-height: 38px;
  margin-top: 6px;
  padding: 0 12px;
  border: 0;
  border-radius: var(--radius-md);
  outline: 0;
  background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
  color: var(--md-on-surface);
  font-family: inherit;
  font-size: var(--fs-14);

  &:focus { box-shadow: 0 0 0 2px color-mix(in srgb, var(--md-primary) 60%, transparent); }
}
</style>
