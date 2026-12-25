// 脚本写的几项内容。没写的保持原来的样子，写成 null 或者写错了类型的回到默认值，
// 所以新建一块和只改几项读的是同一套规则
import type { ModIcon, ModIconLayer } from '../types'
import { clamp, isFields, listOf, numberOf, textOf, type Fields } from '../read'
import type { PagePrimitive } from './model'

export const SHORT_CHARS = 512
export const LONG_CHARS = 10_000
export const MAX_ITEMS = 1_000
const MAX_URL_CHARS = 2_048
const MAX_LAYERS = 8
const MAX_PATH_CHARS = 4_096
const HANDLER = '@'

export const isPrimitive = (value: unknown): value is PagePrimitive =>
  typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean'

/** 脚本里的函数，这里只有编号 */
export function handlerOf(value: unknown): number | null {
  const number = isFields(value) ? value[HANDLER] : null
  return typeof number === 'number' && Number.isSafeInteger(number) ? number : null
}

export const handlerFor = (number: number): Fields => ({ [HANDLER]: number })

export function flagOf(value: unknown): boolean | null {
  if (typeof value === 'boolean') return value
  return value === 'true' ? true : value === 'false' ? false : null
}

export function isWebAddress(text: string): boolean {
  if (text.length > MAX_URL_CHARS || !/^https?:\/\//i.test(text)) return false
  try {
    return !!new URL(text).hostname
  } catch {
    return false
  }
}

/** 列表里可以只写文字，等于只有标题 */
export const objectsOf = (value: unknown): Fields[] => listOf(value).slice(0, MAX_ITEMS)
  .map(item => (isPrimitive(item) ? { title: item } : item)).filter(isFields)

const orElse = (value: unknown, fallback: number): number => numberOf(value) ?? fallback

function layerOf(value: unknown): ModIconLayer | null {
  if (!isFields(value) || typeof value.path !== 'string' || !value.path || value.path.length > MAX_PATH_CHARS) return null
  const stroke = numberOf(value.stroke)
  return {
    path: value.path,
    ...(typeof value.color === 'string' ? { color: value.color } : {}),
    ...(stroke == null ? {} : { stroke: clamp(stroke, 0, 24) }),
    alpha: clamp(orElse(value.alpha, 1), 0, 1),
    x: clamp(orElse(value.x, 0), -48, 48),
    y: clamp(orElse(value.y, 0), -48, 48),
    scale: clamp(orElse(value.scale, 1), 0, 8),
    rotate: orElse(value.rotate, 0) % 360,
    evenOdd: value.evenOdd === true,
  }
}

function layersOf(value: unknown): ModIconLayer[] | null {
  const given = listOf(value)
  const layers = given.map(layerOf).filter((layer): layer is ModIconLayer => !!layer)
  return layers.length && layers.length === given.length && layers.length <= MAX_LAYERS ? layers : null
}

/** 脚本这边已经把路径和图层都写成 `{ layers }` 了 */
export function iconOf(value: unknown): ModIcon | null {
  const layers = isFields(value) ? layersOf(value.layers) : null
  if (!layers) return null
  const selected = layersOf((value as Fields).selected)
  return selected ? { layers, selected } : { layers }
}

export class BlockFields {
  constructor(private readonly values: Fields) {}

  get(name: string): unknown {
    return this.values[name]
  }

  has(name: string): boolean {
    return this.values[name] !== undefined
  }

  read<T>(name: string, old: T, empty: T, read: (value: unknown) => T | null): T {
    return this.has(name) ? read(this.values[name]) ?? empty : old
  }

  text(name: string, old = '', limit = SHORT_CHARS): string {
    return this.read(name, old, '', value => textOf(value)?.slice(0, limit) ?? null)
  }

  /** 分得清空的文字和没写的那种 */
  words(name: string, old: string | null): string | null {
    return this.read(name, old, null, value => textOf(value)?.slice(0, LONG_CHARS) ?? null)
  }

  flag(name: string, old: boolean, empty = false): boolean {
    return this.read(name, old, empty, flagOf)
  }

  /** 控件的值，写成 null 就是没有写 */
  switched(name: string, old: boolean | null): boolean | null {
    return this.read(name, old, null, flagOf)
  }

  number(name: string, old: number, empty = 0): number {
    return this.read(name, old, empty, numberOf)
  }

  position(name: string, old: number | null): number | null {
    return this.read(name, old, null, numberOf)
  }

  /** 从 0 到 1，没有时是空 */
  portion(name: string, old: number | null): number | null {
    const value = this.position(name, old)
    return value == null ? null : clamp(value, 0, 1)
  }

  count(name: string): number | null {
    const value = numberOf(this.values[name])
    return value != null && Number.isInteger(value) && value >= 0 ? value : null
  }

  primitive(name: string, old: PagePrimitive | null): PagePrimitive | null {
    return this.read(name, old, null, value => (isPrimitive(value) && String(value).length <= SHORT_CHARS ? value : null))
  }

  /** 第一个是默认的，大小写不算 */
  choice<T extends string>(name: string, old: T, choices: readonly T[]): T {
    return this.read(name, old, choices[0], value => namedIn(value, choices))
  }

  /** 几个写在一起的短文字，例如一行里的几项说明 */
  texts(name: string, old: string[], limit: number): string[] {
    return this.read(name, old, [], value => listOf(value).map(item => textOf(item)?.slice(0, SHORT_CHARS) ?? '')
      .filter(Boolean).slice(0, limit))
  }

  /** 网页地址，只认 http 和 https */
  web(name: string): string | null {
    const text = textOf(this.values[name])
    return text && isWebAddress(text) ? text : null
  }

  handler(name: string, old: number | null): number | null {
    return this.read(name, old, null, handlerOf)
  }

  list(name: string): Fields[] | null {
    return this.has(name) ? objectsOf(this.values[name]) : null
  }

  items(name: string): BlockFields[] | null {
    return this.list(name)?.map(item => new BlockFields(item)) ?? null
  }
}

export function namedIn<T extends string>(value: unknown, choices: readonly T[]): T | null {
  const name = textOf(value)?.toLowerCase()
  return choices.find(choice => choice.toLowerCase() === name) ?? null
}
