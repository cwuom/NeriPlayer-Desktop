// 模组写的颜色和排版。大小都有上限，写得再离谱也只是难看，不会把界面卡住
import { clamp, isFields, listOf, numberOf, textOf } from '../read'
import { BlockFields, namedIn } from './fields'

/** `role` 是主题色的名字，跟着深浅色和主题变；写死的颜色是 `rgb`。`alpha` 再乘上一层透明度 */
export interface PageColor { role: string | null, rgb: [number, number, number] | null, alpha: number }
/** 0 度从左到右，90 度从上到下 */
export interface PageGradient { colors: PageColor[], angle: number }
export interface PageBorder { width: number, color: PageColor }
export interface PageEdges { top: number, right: number, bottom: number, left: number }
/** `px` 是写死的大小，`part` 是占上一层的多少，1 就是占满 */
export interface ViewSize { px: number | null, part: number | null }

const ALIGNS = ['start', 'center', 'end', 'stretch'] as const
const JUSTIFIES = ['start', 'center', 'end', 'between', 'around', 'evenly'] as const
export type ViewAlign = typeof ALIGNS[number]
export type ViewJustify = typeof JUSTIFIES[number]

/** `corners` 从左上起顺时针，`FULL_CORNER` 是圆到底。旋转、缩放、透明、虚化和位移不挤开旁边的内容 */
export interface ViewStyle {
  padding: PageEdges
  gap: number
  align: ViewAlign
  justify: ViewJustify
  width: ViewSize | null
  height: ViewSize | null
  weight: number | null
  ratio: number | null
  color: PageColor | null
  gradient: PageGradient | null
  border: PageBorder | null
  corners: number[]
  shadow: number
  alpha: number
  rotate: number
  scale: number
  offset: [number, number]
  blur: number
}

export const FULL_CORNER = 1_000
const MAX_EDGE = 200
export const MAX_SIDE = 2_000
const MAX_TURN = 3_600
const MAX_BORDER = 16
const MAX_GRADIENT = 6

const NO_EDGES: PageEdges = { top: 0, right: 0, bottom: 0, left: 0 }
export const PLAIN_STYLE: ViewStyle = {
  padding: NO_EDGES, gap: 0, align: 'start', justify: 'start', width: null, height: null, weight: null, ratio: null,
  color: null, gradient: null, border: null, corners: [], shadow: 0, alpha: 1, rotate: 0, scale: 1, offset: [0, 0], blur: 0,
}

const ROLES = new Set([
  'primary', 'onPrimary', 'primaryContainer', 'onPrimaryContainer', 'secondary', 'onSecondary', 'secondaryContainer', 'onSecondaryContainer',
  'tertiary', 'onTertiary', 'tertiaryContainer', 'onTertiaryContainer', 'error', 'onError', 'errorContainer', 'onErrorContainer',
  'background', 'onBackground', 'surface', 'onSurface', 'surfaceVariant', 'onSurfaceVariant',
  'surfaceContainerLowest', 'surfaceContainerLow', 'surfaceContainer', 'surfaceContainerHigh', 'surfaceContainerHighest',
  'inverseSurface', 'inverseOnSurface', 'inversePrimary', 'outline', 'outlineVariant', 'transparent', 'black', 'white',
])

const roleColor = (role: string, alpha = 1): PageColor => ({ role, rgb: null, alpha })

function hexColor(text: string, alpha: number): PageColor | null {
  const digits = /^#([0-9a-f]{2})?([0-9a-f]{6})$/i.exec(text)
  if (!digits) return null
  const value = parseInt(digits[2], 16)
  const own = digits[1] ? parseInt(digits[1], 16) / 255 : 1
  return { role: null, rgb: [value >> 16, value >> 8 & 255, value & 255], alpha: own * alpha }
}

/** `primary`、`primary/0.4`、`#4F6BED` 或者 `#804F6BED`，八位的前两位是透明度 */
export function parseColor(text: string): PageColor | null {
  const [name, part] = [text.split('/')[0], text.includes('/') ? text.slice(text.indexOf('/') + 1) : '1']
  const alpha = numberOf(part)
  if (alpha == null || alpha < 0 || alpha > 1) return null
  return ROLES.has(name) ? roleColor(name, alpha) : hexColor(name, alpha)
}

/** 认不出来的颜色当作没写，由 `color` 告诉写模组的人 */
export type ColorReader = (value: unknown) => PageColor | null

const within = (most: number) => (value: number): number => clamp(value, 0, most)

function numbersOf(value: unknown, count: number): number[] | null {
  const numbers = listOf(value).map(numberOf)
  return numbers.length === count && numbers.every((number): number is number => number != null) ? numbers : null
}

/** 一个数是四边都一样，两个数是上下和左右，四个数从上面起顺时针，和网页里的写法一样 */
function edgesOf(value: unknown): PageEdges | null {
  if (isFields(value)) {
    const side = new BlockFields(value)
    const of = (name: string, both: string) => clamp(side.number(name, side.number(both, 0)), 0, MAX_EDGE)
    return { top: of('top', 'vertical'), right: of('right', 'horizontal'), bottom: of('bottom', 'vertical'), left: of('left', 'horizontal') }
  }
  const one = numberOf(value)
  const sides = one == null ? numbersOf(value, 2) ?? numbersOf(value, 4) : [one, one]
  if (!sides) return null
  const [top, right, bottom = top, left = right] = sides.map(within(MAX_EDGE))
  return { top, right, bottom, left }
}

/** 数字是固定的大小，`'fill'` 占满，`'50%'` 占一半，`'wrap'` 由内容决定 */
function sizeOf(value: unknown): ViewSize | null {
  const px = numberOf(value)
  if (px != null) return { px: clamp(px, 0, MAX_SIDE), part: null }
  if (value === 'fill') return { px: null, part: 1 }
  const part = typeof value === 'string' && value.endsWith('%') ? numberOf(value.slice(0, -1)) : null
  return part == null ? null : { px: null, part: clamp(part / 100, 0, 1) }
}

function cornersOf(value: unknown): number[] | null {
  if (value === 'full') return Array.from({ length: 4 }, () => FULL_CORNER)
  const one = numberOf(value)
  const corners = one == null ? numbersOf(value, 4) : [one, one, one, one]
  return corners?.map(within(FULL_CORNER)) ?? null
}

/** `['primary', 'tertiary']` 或者 `{ colors, angle }` */
function gradientOf(value: unknown, color: ColorReader): PageGradient | null {
  const fields = isFields(value) ? value : null
  const colors = listOf(fields ? fields.colors : value).slice(0, MAX_GRADIENT).map(color).filter((one): one is PageColor => !!one)
  return colors.length < 2 ? null : { colors, angle: numberOf(fields?.angle) ?? 90 }
}

function borderOf(value: unknown, color: ColorReader): PageBorder | null {
  const width = isFields(value) ? numberOf(value.width) ?? 1 : numberOf(value)
  if (width == null) return null
  return { width: clamp(width, 0, MAX_BORDER), color: isFields(value) && color(value.color) || roleColor('outlineVariant') }
}

function offsetOf(value: unknown): [number, number] | null {
  const numbers = numbersOf(value, 2)?.map(number => clamp(number, -MAX_SIDE, MAX_SIDE))
  return numbers ? [numbers[0], numbers[1]] : null
}

const limited = (value: number | null, low: number, high: number): number | null => (value == null ? null : clamp(value, low, high))

/** 放在哪里、留多大 */
const placed = (given: BlockFields, old: ViewStyle) => ({
  padding: given.read('padding', old.padding, NO_EDGES, edgesOf),
  gap: clamp(given.number('gap', old.gap), 0, MAX_EDGE),
  align: given.choice('align', old.align, ALIGNS),
  justify: given.choice('justify', old.justify, JUSTIFIES),
  width: given.read('width', old.width, null, sizeOf),
  height: given.read('height', old.height, null, sizeOf),
  weight: limited(given.position('weight', old.weight), 0.01, 100),
  ratio: limited(given.position('ratio', old.ratio), 0.1, 10),
})

/** 只换写了的那几项。写成 null 时全部回到原样 */
export function readStyle(value: unknown, old: ViewStyle, color: ColorReader): ViewStyle {
  if (value === undefined) return old
  if (!isFields(value)) return value === null ? PLAIN_STYLE : old
  const given = new BlockFields(value)
  return {
    ...placed(given, old),
    color: given.read('color', old.color, null, color),
    gradient: given.read('gradient', old.gradient, null, one => gradientOf(one, color)),
    border: given.read('border', old.border, null, one => borderOf(one, color)),
    corners: given.read('corner', old.corners, [], cornersOf),
    shadow: clamp(given.number('shadow', old.shadow), 0, 32),
    alpha: clamp(given.number('alpha', old.alpha, 1), 0, 1),
    rotate: clamp(given.number('rotate', old.rotate), -MAX_TURN, MAX_TURN),
    scale: clamp(given.number('scale', old.scale, 1), 0, 4),
    offset: given.read('offset', old.offset, [0, 0], offsetOf),
    blur: clamp(given.number('blur', old.blur), 0, 64),
  }
}

export const readAlign = (value: unknown) => namedIn(value, ['start', 'center', 'end'] as const)

/** 告诉写模组的人时用原文，没写的不用说 */
export const writtenColor = (value: unknown): string => textOf(value) ?? ''
