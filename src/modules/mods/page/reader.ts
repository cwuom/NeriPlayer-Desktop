// 把脚本交来的内容块读成应用能画的样子。类型和长度都不可信：写错的按没写处理，太长的截短，
// 不认识的块跳过，这样用了新内容块的模组在旧版应用里也还能看
import type { TrackInfo } from '@/types/track'
import { fieldsOf, isFields, listOf, textOf, type Fields } from '../read'
import type { ModIcon, ModPageTarget } from '../types'
import { BlockFields, handlerOf, iconOf, isPrimitive, objectsOf } from './fields'
import type {
  PageAction, PageBlock, PageButton, PageButtonStyle, PageCover, PagedBlock, PageOption, PagePaging, PageRow, PageSwipe,
} from './model'
import { parseColor, readStyle, writtenColor, type PageColor, type ViewStyle } from './styles'
import { kindOf } from './kinds'

export const MAX_BLOCKS = 200
const MAX_DEPTH = 8
const MAX_NESTED = 1_000
const MAX_MENU = 12
const MAX_ROW_BUTTONS = 3
const MAX_BADGE_CHARS = 24
const MAX_OPTIONS = 200
const MAX_BUTTONS = 12
const MAX_KEY_CHARS = 100
const MAX_URL_CHARS = 200
const MAX_PARAMS_CHARS = 8_000
/** 路径的第一个指令后面一定是数字，连着两个字母的就是名字 */
const ICON_NAME = /^[A-Za-z]{2}[A-Za-z0-9]*$/
const BUTTON_STYLES: readonly PageButtonStyle[] = ['tonal', 'primary', 'outline', 'text', 'danger']

/** 只带上打开它们需要的几项，免得把脚本附带的一大段内容记进页面地址 */
const NATIVE_FIELDS = {
  playlist: ['id', 'title', 'description', 'coverUrl', 'songCount', 'editable'],
  album: ['id', 'title', 'artist', 'coverUrl', 'songCount', 'date'],
  artist: ['id', 'name', 'coverUrl', 'detail'],
} as const
export type NativeKind = keyof typeof NATIVE_FIELDS
export const NATIVE_KINDS = Object.keys(NATIVE_FIELDS) as NativeKind[]

const NO_TARGET: ModPageTarget = { page: '', params: {}, playlist: null, album: null, artist: null, section: null }
export const pageTarget = (page: string, params: Fields = {}): ModPageTarget => ({ ...NO_TARGET, page, params })

function nativeOf(kind: NativeKind, value: unknown): Fields | null {
  if (!isFields(value)) return null
  return Object.fromEntries(NATIVE_FIELDS[kind].filter(name => value[name] !== undefined).map(name => [name, value[name]]))
}

/** 页面和参数，或者自己音源里的一个歌单、专辑或歌手。参数会写进页面的地址，所以不能太长 */
export function targetOf(value: unknown): ModPageTarget | null {
  const fields = fieldsOf(value)
  const target: ModPageTarget = {
    ...NO_TARGET, page: textOf(fields.page) ?? '', params: fieldsOf(fields.params),
    playlist: nativeOf('playlist', fields.playlist), album: nativeOf('album', fields.album), artist: nativeOf('artist', fields.artist),
  }
  const goes = !!target.page || NATIVE_KINDS.some(kind => target[kind])
  return goes && JSON.stringify(target.params).length <= MAX_PARAMS_CHARS ? target : null
}

/** 读一页时要问应用的几件事 */
export interface ReaderHost {
  /** 模组写的图片能不能用，不能用的是空文字 */
  picture: (url: string) => string
  song: (value: unknown) => TrackInfo | null
  glyph: (name: string) => ModIcon | null
  /** 告诉写模组的人少了什么 */
  note: (message: string) => void
}

/** 一页里的编号不能重复，重复的和没写的按种类各数各的，前面多出或者少了别的内容时，后面的还是原来那一个 */
export class KeyRing {
  private readonly used: Set<string>
  private readonly next = new Map<string, number>()
  private readonly first: number

  constructor(used: Iterable<string> = [], first?: number) {
    this.used = new Set(used)
    this.first = first ?? this.used.size
  }

  take(id: string | null, prefix: string): string {
    if (id != null && !this.used.has(id)) return this.keep(id)
    for (;;) {
      const number = this.next.get(prefix) ?? this.first
      this.next.set(prefix, number + 1)
      if (!this.used.has(`${prefix}#${number}`)) return this.keep(`${prefix}#${number}`)
    }
  }

  private keep(key: string): string {
    this.used.add(key)
    return key
  }
}

function idOf(value: Fields): string | null {
  const id = textOf(value.id)
  return id && id.length <= MAX_KEY_CHARS ? id : null
}

/** 可以只写文字，也可以在数组里写 `条件 && 内容块` */
function flat(value: unknown): Fields[] {
  if (Array.isArray(value)) return value.flatMap(flat)
  if (isFields(value)) return [value]
  return typeof value === 'string' && value ? [{ type: 'text', text: value }] : []
}

const BLANK_BUTTON: PageButton = { title: '', icon: null, style: 'tonal', enabled: true, action: null }

export class BlockReader {
  private keys: KeyRing
  private depth = 0
  private nested = 0

  /** `taken` 是这次不换的那些内容已经用掉的编号 */
  constructor(private readonly host: ReaderHost, taken: Iterable<string> = []) {
    this.keys = new KeyRing(taken, 0)
  }

  note(message: string): void {
    this.host.note(message)
  }

  blocks(values: unknown): PageBlock[] {
    const given = listOf(values)
    if (given.length > MAX_BLOCKS) this.note(`only the first ${MAX_BLOCKS} blocks of ${given.length} are shown`)
    this.keys = new KeyRing()
    this.nested = 0
    return given.slice(0, MAX_BLOCKS).filter(isFields).map(value => this.block(value, '')).filter((block): block is PageBlock => !!block)
  }

  private block(value: Fields, inside: string): PageBlock | null {
    const type = (textOf(value.type) ?? '').slice(0, MAX_KEY_CHARS)
    const kind = kindOf(type)
    if (!kind) {
      this.note(`there is no block type '${type}' in this version, it was skipped`)
      return null
    }
    return kind.fill(this, kind.blank(this.keys.take(idOf(value), inside + type)), new BlockFields(value))
  }

  /** 装在 `holder` 里面的内容块。没写编号的从 `holder` 数起，别处多了或者少了什么，里面的还是原来那一个 */
  inside(holder: string, value: unknown): PageBlock[] {
    if (this.depth >= MAX_DEPTH) {
      this.note(`blocks can be nested up to ${MAX_DEPTH} levels, the rest is left out`)
      return []
    }
    this.depth++
    const blocks = flat(value).map(child => this.nestedBlock(child, holder))
    this.depth--
    return blocks.filter((block): block is PageBlock => !!block)
  }

  private nestedBlock(child: Fields, holder: string): PageBlock | null {
    if (++this.nested <= MAX_NESTED) return this.block(child, `${holder}/`)
    this.note(`a page holds up to ${MAX_NESTED} nested blocks`)
    return null
  }

  /** 只改几项，没提到的保持原样 */
  change(block: PageBlock, change: Fields): PageBlock {
    return kindOf(block.type)?.fill(this, block, new BlockFields(change)) ?? block
  }

  /** 接在后面的一页 */
  append(block: PagedBlock, items: unknown, paging: PagePaging | null): PagedBlock {
    const values = objectsOf(items)
    if (block.type === 'list') return { ...block, items: [...block.items, ...this.rows(values, new KeyRing(block.items.map(row => row.key)))], paging }
    if (block.type === 'songs') return { ...block, items: [...block.items, ...this.songs(values)], paging }
    const ring = new KeyRing(block.items.map(cover => cover.key))
    return { ...block, items: [...block.items, ...this.covers(block.type, values, ring)], paging }
  }

  songs(values: readonly unknown[]): TrackInfo[] {
    const found = values.map(value => this.host.song(value)).filter((song): song is TrackInfo => !!song)
    if (found.length < values.length) {
      this.note(`${values.length - found.length} songs were not recognized. A song needs id and title, and source unless it is your own`)
    }
    return found
  }

  rows(values: readonly Fields[], keys = new KeyRing()): PageRow[] {
    return values.map(value => {
      const fields = new BlockFields(value)
      return {
        key: keys.take(idOf(value), 'row'),
        title: fields.text('title'),
        detail: fields.text('detail'),
        icon: this.icon(fields, null),
        cover: this.picture(value.coverUrl),
        value: fields.text('value'),
        danger: fields.flag('danger', false),
        enabled: fields.flag('enabled', true, true),
        action: this.action(fields, null),
        menu: this.buttons(fields, [], MAX_MENU, 'menu'),
        buttons: this.buttons(fields, [], MAX_ROW_BUTTONS, 'buttons'),
        swipe: this.swipe(value.swipe),
      }
    })
  }

  /** 直接写一个按钮时是往左滑露出来的那一边 */
  private swipe(value: unknown): PageSwipe | null {
    if (!isFields(value)) return null
    const fields = new BlockFields(value)
    const sides: PageSwipe = { start: this.oneButton(fields, null, 'start'), end: this.oneButton(fields, null, 'end') }
    if (sides.start || sides.end) return sides
    const only = this.button(fields)
    return only.action ? { start: null, end: only } : null
  }

  covers(type: 'covers' | 'playlists', values: readonly Fields[], keys = new KeyRing()): PageCover[] {
    const playlist = type === 'playlists'
    return values.map(value => {
      const fields = new BlockFields(value)
      const opens: PageAction | null = playlist ? { run: null, open: { ...NO_TARGET, playlist: nativeOf('playlist', value) } } : null
      return {
        key: keys.take(idOf(value), 'cover'),
        title: fields.text('title'),
        detail: fields.text('detail', playlist ? fields.text('description') : ''),
        count: fields.count('songCount'),
        cover: this.picture(value.coverUrl),
        icon: this.icon(fields, null),
        action: this.action(fields, opens),
        badge: fields.text('badge', '', MAX_BADGE_CHARS),
        overlay: this.oneButton(fields, null, 'overlay'),
      }
    })
  }

  options(fields: BlockFields, old: PageOption[]): PageOption[] {
    const items = fields.items('options')
    if (!items) return old
    const made = new Map<PageOption['value'], PageOption>()
    for (const option of items.slice(0, MAX_OPTIONS)) {
      const value = option.primitive('value', null) ?? option.primitive('title', null)
      if (value != null && !made.has(value)) made.set(value, { value, title: option.text('title', String(value)), icon: this.icon(option, null) })
    }
    return [...made.values()]
  }

  buttons(fields: BlockFields, old: PageButton[], limit = MAX_BUTTONS, name = 'items'): PageButton[] {
    return fields.items(name)?.slice(0, limit).map(item => this.button(item)) ?? old
  }

  /** 应用自带图标的名字也认，名单在指南里 */
  icon(fields: BlockFields, old: ModIcon | null): ModIcon | null {
    return fields.read('icon', old, null, value => this.namedIcon(iconOf(value)))
  }

  private namedIcon(icon: ModIcon | null): ModIcon | null {
    const name = icon?.layers.length === 1 ? icon.layers[0].path : ''
    if (!ICON_NAME.test(name)) return icon
    const glyph = this.host.glyph(name)
    if (!glyph) this.note(`there is no icon called ${name}, the names are in the guide`)
    return glyph
  }

  button(fields: BlockFields, old: PageButton = BLANK_BUTTON): PageButton {
    return {
      title: fields.text('title', old.title),
      icon: this.icon(fields, old.icon),
      style: fields.choice('style', old.style, BUTTON_STYLES),
      enabled: fields.flag('enabled', old.enabled, true),
      action: this.action(fields, old.action),
    }
  }

  /** 标题右边、提示下面这类只放得下一个的按钮 */
  oneButton(fields: BlockFields, old: PageButton | null, name = 'button'): PageButton | null {
    return fields.read(name, old, null, value => (isFields(value) ? this.button(new BlockFields(value)) : null))
  }

  /** 长按只有脚本处理得了 */
  longAction(fields: BlockFields, old: PageAction | null): PageAction | null {
    const run = fields.handler('onLongClick', old?.run ?? null)
    return run == null ? null : { run, open: null }
  }

  action(fields: BlockFields, old: PageAction | null): PageAction | null {
    const run = fields.handler('onClick', old?.run ?? null)
    const open = fields.read('open', old?.open ?? null, null, value => this.target(value))
    return run == null && !open ? null : { run, open }
  }

  private target(value: unknown): ModPageTarget | null {
    if (value == null) return null
    if (isPrimitive(value)) return pageTarget(String(value))
    const target = targetOf(value)
    if (!target) this.note('open needs a page id, { page, params }, { playlist }, { album } or { artist }')
    return target
  }

  picture(value: unknown): string | null {
    const url = textOf(value)
    if (!url) return null
    const allowed = this.host.picture(url)
    if (allowed) return allowed
    this.note(`a picture was left out. Its host has to be listed in @permission network, or its path in the package has to be right: ${url.slice(0, MAX_URL_CHARS)}`)
    return null
  }

  /** 认不出来的颜色当作没写 */
  readonly color = (value: unknown): PageColor | null => {
    const text = writtenColor(value)
    if (!text) return null
    const color = parseColor(text)
    if (!color) this.note(`unknown color ${text.slice(0, MAX_KEY_CHARS)}. Use a theme name such as primary, primary/0.4 or #RRGGBB`)
    return color
  }

  colorIn(fields: BlockFields, old: PageColor | null): PageColor | null {
    return fields.read('color', old, null, this.color)
  }

  style(fields: BlockFields, old: ViewStyle): ViewStyle {
    return readStyle(fields.get('style'), old, this.color)
  }

  paging(fields: BlockFields, old: PagePaging | null): PagePaging | null {
    return fields.read('more', old, null, value => {
      const run = handlerOf(value)
      return run == null ? null : { run, next: 2, failed: false }
    })
  }
}
