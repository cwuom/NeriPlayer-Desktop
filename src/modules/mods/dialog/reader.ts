// 核对模组交来的弹窗内容。文字太长会截短，写错的值一律说清楚错在哪里，不悄悄换成别的样子。
// 说明和手机端一字不差，模组的作者在两边看到的是同一句
import { ModFailure } from '../failure'
import { isFields, numberOf, textOf, type Fields } from '../read'
import type { ModIcon, ModPageTarget, ModSetting, ModSettingOption, ModSettingValue } from '../types'
import { flagOf, iconOf, isPrimitive } from '../page/fields'
import type { GlyphLookup } from '../page/glyphs'
import { pageTarget } from '../page/reader'
import type {
  ModDialog, ModDialogButton, ModDialogChoice, ModDialogField, ModDialogIcon, ModDialogImage, ModDialogItem, ModProgress, ModProgressStep,
} from './model'

const MAX_TITLE = 100
const MAX_MESSAGE = 4_000
const MAX_PROGRESS_MESSAGE = 200
const MAX_ROWS = 500
const MAX_FIELDS = 20
const MAX_BUTTONS = 2
const MAX_BUTTON = 20
const NO_TITLE = 'a dialog needs a title'
const KEY = /^[A-Za-z][A-Za-z0-9_]{0,63}$/
/** 路径的第一个指令后面一定是数字，连着两个字母的就是名字 */
const GLYPH_NAME = /^[A-Za-z]{2}[A-Za-z0-9]*$/
const PATH = /^\s*[Mm][\d\s.,eE+\-MmLlHhVvCcSsQqTtAaZz]{1,4095}$/

export interface DialogHost {
  glyph: GlyphLookup
  /** 能显示的地址，模组不能连的网站是空文字 */
  picture: (url: string) => string
}

const fail = (message: string): never => { throw new ModFailure(message) }
const given = (value: unknown): unknown => value ?? null

function words(source: Fields, name: string, limit = Infinity): string | null {
  const text = textOf(source[name])
  return text == null || limit === Infinity ? text : text.slice(0, limit)
}

function listIn(source: Fields, name: string): unknown[] {
  const value = given(source[name])
  if (value === null) return []
  return Array.isArray(value) ? value as unknown[] : fail(`${name} of a dialog is a list`)
}

function nameOf(value: unknown, what: string): string {
  const title = isFields(value) ? words(value, 'title') : null
  return title?.trim() ? title : fail(`every ${what} of a dialog needs a title`)
}

/** 应用自带图标的名字、一段路径，或者 `neri.ui.icon` 那样的图层 */
export function readIcon(value: unknown, glyph: GlyphLookup): ModIcon | null {
  if (given(value) === null) return null
  if (typeof value !== 'string') return iconOf(value) ?? fail('an icon of the dialog cannot be drawn')
  if (GLYPH_NAME.test(value)) return glyph(value) ?? fail(`unknown icon: ${value}. The names are in the guide`)
  return PATH.test(value) ? iconOf({ layers: [{ path: value }] }) : fail('an icon of the dialog cannot be drawn')
}

const dialogIcon = (value: unknown, host: DialogHost): ModDialogIcon | null => (value === 'mod' ? 'own' : readIcon(value, host.glyph))

/** 显示的标题会截短，交还给模组的仍然是它给的原文 */
function readItem(value: unknown, host: DialogHost): ModDialogItem {
  const title = nameOf(value, 'item')
  const row = value as Fields
  const type = words(row, 'type')
  if (type != null && type !== 'heading') fail(`unknown item type: ${type}. It is heading or left out`)
  return {
    title: title.slice(0, MAX_TITLE), detail: words(row, 'detail', MAX_TITLE) ?? '', answer: given(row.value) ?? title,
    icon: readIcon(row.icon, host.glyph), heading: type === 'heading',
  }
}

const TONES: Record<string, boolean> = { normal: false, danger: true }

function readButton(value: unknown): ModDialogButton {
  const title = nameOf(value, 'button')
  const button = value as Fields
  const tone = words(button, 'tone') ?? 'normal'
  if (!Object.prototype.hasOwnProperty.call(TONES, tone)) fail(`unknown button tone: ${tone}. It is normal or danger`)
  return { title: title.slice(0, MAX_BUTTON), answer: given(button.value) ?? title, danger: TONES[tone] }
}

const optionOf = (value: unknown): ModSettingOption | null => {
  const text = isFields(value) ? words(value, 'value') : textOf(value)
  const title = isFields(value) ? words(value, 'title') : null
  return text == null ? null : { value: text, ...(title == null ? {} : { title }) }
}

const rangeIn = ({ min, max, step }: Fields): Pick<ModSetting, 'min' | 'max' | 'step'> =>
  ({ min: numberOf(min) ?? 0, max: numberOf(max) ?? 1, step: numberOf(step) ?? 0 })

const isSliderRange = ({ min, max, step }: ModSetting): boolean => Math.fround(min) < Math.fround(max) && step >= 0

function isUsable(setting: ModSetting): boolean {
  if (!KEY.test(setting.key) || !setting.title.trim()) return false
  if (setting.type === 'select') return setting.options.length > 0
  return setting.type !== 'slider' || isSliderRange(setting)
}

function readControl(field: Fields, type: ModSetting['type']): ModSetting {
  const setting: ModSetting = {
    key: words(field, 'key') ?? '', type, title: words(field, 'title') ?? '', description: words(field, 'description') ?? '',
    options: listIn(field, 'options').map(optionOf).filter((option): option is ModSettingOption => !!option),
    ...rangeIn(field),
    ...(isPrimitive(field.default) ? { default: field.default } : {}),
  }
  return isUsable(setting) ? setting : fail(`invalid dialog field: ${setting.key}`)
}

function countIn(field: Fields, name: string): number | null {
  if (given(field[name]) === null) return null
  const count = numberOf(field[name])
  return count != null && Number.isInteger(count) ? count : fail(`${name} is a whole number`)
}

function flagIn(field: Fields, name: string): boolean {
  return given(field[name]) === null ? false : flagOf(field[name]) ?? fail(`${name} is true or false`)
}

const same = (one: unknown, other: unknown): boolean => one === other || JSON.stringify(one) === JSON.stringify(other)

/** 上次选过的可能已经不在了，找不到的当作没选 */
function pickedIn(field: Fields, options: ModDialogItem[], multiple: boolean, max: number): number[] {
  const wanted = given(field.default)
  if (wanted === null) return []
  if (multiple && !Array.isArray(wanted)) fail('the default of a choice with multiple is a list')
  const values = multiple ? wanted as unknown[] : [wanted]
  const rows = values.map(value => options.findIndex(option => !option.heading && same(option.answer, value))).filter(index => index >= 0)
  return [...new Set(rows.slice(0, max))]
}

/** 最少和最多能选几个 */
function countsOf(field: Fields, key: string, multiple: boolean, selectable: number): { min: number, max: number } {
  const min = countIn(field, 'min') ?? (multiple ? 0 : 1)
  const max = multiple ? countIn(field, 'max') ?? selectable : 1
  if (!selectable || min < 0 || min > Math.min(max, selectable)) fail(`the choice ${key} needs options, and min and max within their number`)
  return { min, max }
}

function readChoice(field: Fields, host: DialogHost): ModDialogChoice {
  const key = words(field, 'key') ?? ''
  const title = words(field, 'title', MAX_TITLE) ?? ''
  if (!KEY.test(key) || !title.trim()) fail(`invalid dialog field: ${key}`)
  const options = listIn(field, 'options').map(option => readItem(option, host))
  const multiple = flagIn(field, 'multiple')
  const { min, max } = countsOf(field, key, multiple, options.filter(option => !option.heading).length)
  return {
    kind: 'choice', key, title, description: words(field, 'description', MAX_TITLE) ?? '', options, multiple, min, max,
    picked: pickedIn(field, options, multiple, max),
  }
}

const CONTROLS = new Set<string | null>(['switch', 'select', 'slider', 'text'])

function readField(value: unknown, host: DialogHost): ModDialogField {
  if (!isFields(value)) return fail('a field of a dialog is an object with key, type and title')
  const type = words(value, 'type')
  if (type === 'heading') return { kind: 'heading', title: nameOf(value, 'heading').slice(0, MAX_TITLE) }
  if (type === 'choice') return readChoice(value, host)
  if (CONTROLS.has(type)) return { kind: 'control', setting: readControl(value, type as ModSetting['type']) }
  return fail(`unknown field type: ${type}. It is switch, select, slider, text, choice or heading`)
}

const SHAPES = new Set(['wide', 'square'])

function readImage(value: unknown, host: DialogHost): ModDialogImage | null {
  if (given(value) === null) return null
  const image = isFields(value) ? value : { url: value }
  const url = words(image, 'url') ?? fail('an image needs a url')
  const shape = words(image, 'shape') ?? 'wide'
  if (!SHAPES.has(shape)) fail(`unknown image shape: ${shape}. It is wide or square`)
  const usable = host.picture(url) || fail(`this image is not on a site the mod may connect to: ${url.slice(0, MAX_TITLE)}`)
  return { url: usable, wide: shape === 'wide', description: words(image, 'description', MAX_TITLE) ?? '' }
}

const readTitle = (source: Fields): string => {
  const title = words(source, 'title', MAX_TITLE)
  return title?.trim() ? title : fail(NO_TITLE)
}

function isSheet(source: Fields): boolean {
  const style = words(source, 'style') ?? 'dialog'
  if (style !== 'dialog' && style !== 'sheet') fail(`unknown dialog style: ${style}. It is dialog or sheet`)
  return style === 'sheet'
}

const keyOf = (field: ModDialogField): string | null =>
  (field.kind === 'control' ? field.setting.key : field.kind === 'choice' ? field.key : null)

function requireRoom(items: ModDialogItem[], fields: ModDialogField[]): void {
  const rows = fields.reduce((sum, field) => sum + (field.kind === 'choice' ? field.options.length : 0), items.length)
  if (rows > MAX_ROWS || fields.length > MAX_FIELDS) fail(`a dialog holds up to ${MAX_ROWS} items and ${MAX_FIELDS} fields`)
  const keys = fields.map(keyOf).filter(key => key != null)
  if (new Set(keys).size !== keys.length) fail('two fields of a dialog have the same key')
}

function readButtons(source: Fields): ModDialogButton[] {
  const buttons = listIn(source, 'buttons').map(readButton)
  if (buttons.length > MAX_BUTTONS) fail(`a dialog holds up to ${MAX_BUTTONS} buttons besides the cancel button, use items for more`)
  return buttons
}

/** 内容块由脚本里的一页交出来，所以也要能显示页面 */
function readPage(source: Fields, mayShowPages: boolean): ModPageTarget | null {
  const page = isFields(source.page) ? words(source.page, 'page') : null
  if (!page) return null
  if (!mayShowPages) throw new ModFailure('a dialog with blocks needs the permission ui.page', 'denied:ui.page')
  return pageTarget(page)
}

export function readDialog(source: Fields, host: DialogHost, mayShowPages: boolean): ModDialog {
  const items = listIn(source, 'items').map(item => readItem(item, host))
  const fields = listIn(source, 'fields').map(field => readField(field, host))
  requireRoom(items, fields)
  return {
    title: readTitle(source), message: words(source, 'message', MAX_MESSAGE) ?? '', items, fields,
    confirm: words(source, 'confirm', MAX_BUTTON) ?? '', cancel: words(source, 'cancel', MAX_BUTTON) ?? '',
    sheet: isSheet(source), icon: dialogIcon(source.icon, host), image: readImage(source.image, host), buttons: readButtons(source),
    page: readPage(source, mayShowPages),
  }
}

/** 几个小数加起来可能比 1 大一点点，不算写错 */
function readShare(value: unknown): number | null {
  if (given(value) === null) return null
  const share = numberOf(value)
  return share != null && share >= 0 && share <= 1.001 ? Math.min(1, share) : fail('progress goes from 0 to 1, or null when it is not known')
}

export const readProgress = (source: Fields, host: DialogHost): ModProgress => ({
  title: readTitle(source), icon: dialogIcon(source.icon, host), cancel: words(source, 'cancel', MAX_BUTTON) ?? '',
  first: { value: readShare(source.value), message: words(source, 'message', MAX_PROGRESS_MESSAGE) ?? '' },
})

/** 没写的不变，进度写成 null 是不知道还要多久 */
export const readStep = (before: ModProgressStep, source: Fields): ModProgressStep => ({
  value: source.value === undefined ? before.value : readShare(source.value),
  message: words(source, 'message', MAX_PROGRESS_MESSAGE) ?? before.message,
})

const fits = (value: unknown, { min, max }: ModSetting): value is number => typeof value === 'number' && value >= min && value <= max

/** 表单刚打开时的内容。超出范围的数放不进滑块 */
export function startOf(setting: ModSetting): ModSettingValue {
  const value = setting.default
  switch (setting.type) {
    case 'switch': return value === true
    case 'slider': return fits(value, setting) ? value : setting.min
    case 'select': return value ?? setting.options[0].value
    default: return value ?? ''
  }
}
