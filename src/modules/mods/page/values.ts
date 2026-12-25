// 用户能改的控件：脚本给了什么值，现在显示什么，改成新的值以后是什么样
import { clamp, listOf, numberOf, textOf } from '../read'
import { flagOf, isPrimitive } from './fields'
import type { BlockByType, ChipsBlock, PageBlock, PageOption, PagePrimitive, PagerBlock, PagerPage, PageValue, SliderBlock, ValueBlock } from './model'

/** `given` 为空表示脚本没有写值，由应用记着用户改成了什么，`shown` 是这时显示的样子 */
interface ValueRule<T> {
  given: (block: T) => PageValue
  shown: (block: T) => PageValue
  with: (block: T, value: unknown) => T
}

const single = (value: unknown): PagePrimitive | null => (isPrimitive(value) ? value : null)

/** 去掉空的和重复的 */
export const pickedOf = (value: unknown): PagePrimitive[] =>
  [...new Set((Array.isArray(value) ? listOf(value) : [value]).filter(isPrimitive))]

const chipsValue = (block: ChipsBlock, picked: readonly PagePrimitive[]): PageValue =>
  (block.multiple ? [...picked] : picked[0] ?? null)

export const isPicked = (block: ChipsBlock, option: PageOption): boolean => (block.picked ?? []).includes(option.value)

/** 点了一下以后的值。单选的再点一次就取消 */
export function toggledChips(block: ChipsBlock, option: PageOption): PageValue {
  const before = block.picked ?? []
  if (isPicked(block, option)) return chipsValue(block, before.filter(value => value !== option.value))
  return chipsValue(block, block.multiple ? [...before, option.value] : [option.value])
}

export const pagerIndex = (block: PagerBlock): number =>
  Math.max(0, block.pages.findIndex(page => page.option.value === block.value))
export const pagerPage = (block: PagerBlock): PagerPage | null => block.pages[pagerIndex(block)] ?? null

export const sliderPosition = (block: SliderBlock): number => block.value ?? block.min

const RULES: { [K in ValueBlock['type']]: ValueRule<BlockByType<K>> } = {
  tabs: {
    given: block => block.value,
    shown: block => block.value ?? block.options[0]?.value ?? null,
    with: (block, value) => ({ ...block, value: single(value) }),
  },
  pager: {
    given: block => block.value,
    shown: block => pagerPage(block)?.option.value ?? null,
    with: (block, value) => ({ ...block, value: single(value) }),
  },
  chips: {
    given: block => block.picked && chipsValue(block, block.picked),
    shown: block => chipsValue(block, block.picked ?? []),
    with: (block, value) => ({ ...block, picked: pickedOf(value) }),
  },
  input: { given: block => block.value, shown: block => block.value ?? '', with: (block, value) => ({ ...block, value: textOf(value) }) },
  search: { given: block => block.value, shown: block => block.value ?? '', with: (block, value) => ({ ...block, value: textOf(value) }) },
  switch: {
    given: block => block.value,
    shown: block => block.value === true,
    with: (block, value) => ({ ...block, value: flagOf(value) === true }),
  },
  select: { given: block => block.value, shown: block => block.value, with: (block, value) => ({ ...block, value: single(value) }) },
  slider: {
    given: block => block.value,
    shown: sliderPosition,
    with: (block, value) => ({ ...block, value: clamp(numberOf(value) ?? block.min, block.min, block.max) }),
  },
}

const ruleOf = (block: ValueBlock) => RULES[block.type] as unknown as ValueRule<ValueBlock>

export const isValueBlock = (block: PageBlock): block is ValueBlock => block.type in RULES
export const givenOf = (block: ValueBlock): PageValue => ruleOf(block).given(block)
export const shownOf = (block: ValueBlock): PageValue => ruleOf(block).shown(block)
export const withValue = (block: ValueBlock, value: unknown): ValueBlock => ruleOf(block).with(block, value)

export const sameValue = (one: PageValue, other: PageValue): boolean =>
  one === other || JSON.stringify(one) === JSON.stringify(other)
