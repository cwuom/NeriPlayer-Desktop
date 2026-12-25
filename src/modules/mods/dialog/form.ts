// 一个弹窗里填了什么、选了什么，和最后交给模组的回答
import type { ModSetting, ModSettingValue } from '../types'
import type { PageValue } from '../page/model'
import type { ModDialog, ModDialogButton, ModDialogChoice, ModDialogField, ModDialogItem } from './model'
import { startOf } from './reader'

/** 一屏放不下的列表才值得搜 */
const SEARCH_ROWS = 12

/** `choice` 为空时点一下就算回答。连在一起的几行合成一张卡片，`first` 和 `last` 决定圆角画在哪里 */
export type DialogRow =
  | { kind: 'heading', key: string, title: string }
  | { kind: 'control', key: string, setting: ModSetting, first: boolean, last: boolean }
  | { kind: 'title', key: string, choice: ModDialogChoice }
  | { kind: 'option', key: string, choice: ModDialogChoice | null, index: number, item: ModDialogItem, first: boolean, last: boolean }

export interface DialogForm {
  answers: Record<string, ModSettingValue>
  /** 每一组选了哪几行 */
  picked: Record<string, number[]>
}

export const choicesOf = (dialog: ModDialog): ModDialogChoice[] =>
  dialog.fields.filter((field): field is ModDialogChoice => field.kind === 'choice')
const settingsOf = (dialog: ModDialog): ModSetting[] =>
  dialog.fields.flatMap(field => (field.kind === 'control' ? [field.setting] : []))

export const newForm = (dialog: ModDialog): DialogForm => ({
  answers: Object.fromEntries(settingsOf(dialog).map(setting => [setting.key, startOf(setting)])),
  picked: Object.fromEntries(choicesOf(dialog).map(choice => [choice.key, choice.picked])),
})

const isChoosing = (dialog: ModDialog): boolean => dialog.items.some(item => !item.heading)
/** 列表点一行就回答了，除非模组另外写了按钮 */
export const needsButton = (dialog: ModDialog): boolean => !isChoosing(dialog) || dialog.buttons.length > 0
export const isSearchable = (dialog: ModDialog): boolean =>
  choicesOf(dialog).reduce((sum, choice) => sum + choice.options.length, dialog.items.length) > SEARCH_ROWS

const rowsPicked = (form: DialogForm, choice: ModDialogChoice): number[] => form.picked[choice.key] ?? []
export const pickedCount = (form: DialogForm, choice: ModDialogChoice): number => rowsPicked(form, choice).length
export const isPickedRow = (form: DialogForm, choice: ModDialogChoice, index: number): boolean => rowsPicked(form, choice).includes(index)
export const canPick = (form: DialogForm, choice: ModDialogChoice, index: number): boolean =>
  !choice.multiple || isPickedRow(form, choice, index) || pickedCount(form, choice) < choice.max
/** 每组都选够了才能确认 */
export const isComplete = (dialog: ModDialog, form: DialogForm): boolean => choicesOf(dialog).every(choice => pickedCount(form, choice) >= choice.min)

const withPicked = (form: DialogForm, choice: ModDialogChoice, rows: number[]): DialogForm =>
  ({ ...form, picked: { ...form.picked, [choice.key]: rows } })

export function toggled(form: DialogForm, choice: ModDialogChoice, index: number): DialogForm {
  if (!choice.multiple) return withPicked(form, choice, [index])
  const before = rowsPicked(form, choice)
  return withPicked(form, choice, before.includes(index) ? before.filter(row => row !== index) : [...before, index])
}

/** 搜索时只动看得到的那些 */
export function pickedAll(form: DialogForm, choice: ModDialogChoice, rows: readonly number[], wanted: boolean): DialogForm {
  const others = rowsPicked(form, choice).filter(row => !rows.includes(row))
  return withPicked(form, choice, wanted ? [...others, ...rows] : others)
}

/** 有数量上限时全选没有意义 */
export const canPickAll = (choice: ModDialogChoice, shown: readonly number[]): boolean =>
  choice.multiple && choice.max >= selectable(choice) && shown.length > 1

export const selectable = (choice: ModDialogChoice): number => choice.options.filter(option => !option.heading).length

/** 按列表里的顺序交回去，和点的先后无关 */
function picksOf(form: DialogForm, choice: ModDialogChoice): unknown {
  const values = [...rowsPicked(form, choice)].sort((one, other) => one - other).map(row => choice.options[row].answer)
  return choice.multiple ? values : values[0] ?? null
}

/** 点了 `button` 时交给模组的内容，默认的确认按钮是空。`blocks` 是内容块里填的 */
export function answerOf(
  dialog: ModDialog, form: DialogForm, blocks: Record<string, PageValue>, button: ModDialogButton | null,
): unknown {
  const values = { ...blocks, ...form.answers, ...Object.fromEntries(choicesOf(dialog).map(choice => [choice.key, picksOf(form, choice)])) }
  const empty = !Object.keys(values).length
  if (!button) return empty ? true : values
  return empty ? button.answer : { button: button.answer, values }
}

const matches = (item: ModDialogItem, wanted: string): boolean => [item.title, item.detail].some(text => text.toLowerCase().includes(wanted))

/** 从 `start` 这个小标题开始到下一个小标题以前 */
function sectionEnd(items: readonly ModDialogItem[], body: number): number {
  const next = items.findIndex((item, index) => index >= body && item.heading)
  return next < 0 ? items.length : next
}

/** 从 `start` 开始的一段：可能有一个小标题，后面跟着它的几行 */
function sectionAt(items: readonly ModDialogItem[], start: number): { heading: ModDialogItem | null, body: number, end: number } {
  const heading = items[start].heading ? items[start] : null
  const body = heading ? start + 1 : start
  return { heading, body, end: sectionEnd(items, body) }
}

function optionRows(choice: ModDialogChoice | null, items: readonly ModDialogItem[], wanted: string): DialogRow[] {
  const rows: DialogRow[] = []
  const name = choice?.key ?? ''
  for (let start = 0; start < items.length;) {
    const { heading, body, end } = sectionAt(items, start)
    const found = items.map((_, index) => index).slice(body, end).filter(index => matches(items[index], wanted))
    if (heading && (found.length || !wanted)) rows.push({ kind: 'heading', key: `heading:${name}:${start}`, title: heading.title })
    found.forEach((index, at) => rows.push({
      kind: 'option', key: `option:${name}:${index}`, choice, index, item: items[index], first: at === 0, last: at === found.length - 1,
    }))
    start = end
  }
  return rows
}

function fieldRows(field: ModDialogField, index: number, fields: readonly ModDialogField[], wanted: string): DialogRow[] {
  if (field.kind === 'choice') {
    const rows = optionRows(field, field.options, wanted)
    return rows.length ? [{ kind: 'title', key: `title:${field.key}`, choice: field }, ...rows] : []
  }
  if (wanted) return []
  if (field.kind === 'heading') return [{ kind: 'heading', key: `heading:${index}`, title: field.title }]
  return [{
    kind: 'control', key: `field:${field.setting.key}`, setting: field.setting,
    first: fields[index - 1]?.kind !== 'control', last: fields[index + 1]?.kind !== 'control',
  }]
}

/** 搜索时只留下对得上的选项 */
export function dialogRows(dialog: ModDialog, query: string): DialogRow[] {
  const wanted = query.trim().toLowerCase()
  if (dialog.items.length) return optionRows(null, dialog.items, wanted)
  return dialog.fields.flatMap((field, index, fields) => fieldRows(field, index, fields, wanted))
}
