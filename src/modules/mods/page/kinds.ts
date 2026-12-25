// 每种内容块没写任何内容时的样子，和怎么把写了的填进去。自由排版的几种在 layoutKinds.ts
import { clamp } from '../read'
import { LONG_CHARS, type BlockFields } from './fields'
import { layoutKinds } from './layoutKinds'
import type { BlockByType, CoversBlock, InputBlock, PageBlock, PageCoverShape, PageInputKind, PageTone, SliderBlock } from './model'
import type { BlockReader } from './reader'
import { PLAIN_STYLE } from './styles'

/** 新建一块和只改几项用的是同一个 `fill` */
export interface BlockKind<T extends PageBlock> {
  blank: (key: string) => T
  fill: (reader: BlockReader, old: T, given: BlockFields) => T
}
export type BlockKinds<K extends PageBlock['type']> = { [T in K]: BlockKind<BlockByType<T>> }

export const SHAPES: readonly PageCoverShape[] = ['square', 'round', 'wide']
const TONES: readonly PageTone[] = ['info', 'success', 'warning', 'error']
const MAX_SPACE = 200
const MAX_SHELF_ROWS = 5
const MAX_STATS = 60
const MAX_BARS = 200
const MAX_UNIT_CHARS = 16

const contentKinds: BlockKinds<'heading' | 'note' | 'image' | 'progress' | 'divider' | 'space' | 'empty'> = {
  heading: {
    blank: key => ({ type: 'heading', key, text: '', detail: '', button: null, sticky: false, action: null }),
    fill: (reader, old, given) => ({
      ...old, text: given.text('text', old.text), detail: given.text('detail', old.detail), button: reader.oneButton(given, old.button),
      sticky: given.flag('sticky', old.sticky), action: reader.action(given, old.action),
    }),
  },
  note: {
    blank: key => ({ type: 'note', key, title: '', text: '', tone: 'info', button: null }),
    fill: (reader, old, given) => ({
      ...old, title: given.text('title', old.title), text: given.text('text', old.text, LONG_CHARS),
      tone: given.choice('tone', old.tone, TONES), button: reader.oneButton(given, old.button),
    }),
  },
  image: {
    blank: key => ({ type: 'image', key, url: null, ratio: 16 / 9, caption: '', action: null, box: PLAIN_STYLE }),
    fill: (reader, old, given) => ({
      ...old, url: given.has('url') ? reader.picture(given.get('url')) : old.url,
      ratio: clamp(given.number('ratio', old.ratio, 16 / 9), 0.2, 5),
      caption: given.text('caption', old.caption), action: reader.action(given, old.action), box: reader.style(given, old.box),
    }),
  },
  progress: {
    blank: key => ({ type: 'progress', key, title: '', detail: '', value: null }),
    fill: (_, old, given) => ({
      ...old, title: given.text('title', old.title), detail: given.text('detail', old.detail), value: given.portion('value', old.value),
    }),
  },
  divider: { blank: key => ({ type: 'divider', key }), fill: (_, old) => old },
  space: {
    blank: key => ({ type: 'space', key, size: 16 }),
    fill: (_, old, given) => ({ ...old, size: clamp(given.number('size', old.size), 0, MAX_SPACE) }),
  },
  empty: {
    blank: key => ({ type: 'empty', key, title: '', detail: '', icon: null, button: null }),
    fill: (reader, old, given) => ({
      ...old, title: given.text('title', old.title), detail: given.text('detail', old.detail, LONG_CHARS),
      icon: reader.icon(given, old.icon), button: reader.oneButton(given, old.button),
    }),
  },
}

const rowCount = (given: BlockFields, old: number, least: number): number =>
  clamp(Math.trunc(given.number('rows', old, least)), least, MAX_SHELF_ROWS)

function coverKind<T extends 'covers' | 'playlists'>(type: T): BlockKind<CoversBlock & { type: T }> {
  return {
    blank: key => ({ type, key, items: [], grid: false, shape: 'square', paging: null, rows: 1 }),
    fill: (reader, old, given) => {
      const items = given.list('items')
      return {
        ...old, items: items ? reader.covers(type, items) : old.items, grid: given.flag('grid', old.grid),
        shape: given.choice('shape', old.shape, SHAPES), paging: reader.paging(given, old.paging), rows: rowCount(given, old.rows, 1),
      }
    },
  }
}

const listKinds = {
  list: {
    blank: key => ({ type: 'list', key, items: [], paging: null }),
    fill: (reader, old, given) => {
      const items = given.list('items')
      return { ...old, items: items ? reader.rows(items) : old.items, paging: reader.paging(given, old.paging) }
    },
  },
  songs: {
    blank: key => ({ type: 'songs', key, items: [], numbered: true, action: null, paging: null, rows: 0, paged: false }),
    fill: (reader, old, given) => {
      const items = given.list('items')
      return {
        ...old, items: items ? reader.songs(items) : old.items, numbered: given.flag('numbered', old.numbered, true),
        action: reader.action(given, old.action), paging: reader.paging(given, old.paging), rows: rowCount(given, old.rows, 0),
        paged: given.flag('paged', old.paged),
      }
    },
  },
  stats: {
    blank: key => ({ type: 'stats', key, items: [] }),
    fill: (reader, old, given) => ({
      ...old, items: given.items('items')?.slice(0, MAX_STATS).map(item => ({
        title: item.text('title'), value: item.text('value'), detail: item.text('detail'), icon: reader.icon(item, null),
      })) ?? old.items,
    }),
  },
  bars: {
    blank: key => ({ type: 'bars', key, items: [], max: 0 }),
    fill: (_, old, given) => ({
      ...old, max: given.number('max', old.max),
      items: given.items('items')?.slice(0, MAX_BARS).map(item => ({
        title: item.text('title'), value: Math.max(0, item.number('value', 0)), label: item.text('label'),
      })) ?? old.items,
    }),
  },
} satisfies BlockKinds<'list' | 'songs' | 'stats' | 'bars'>

const INPUT_KINDS: readonly PageInputKind[] = ['text', 'search', 'number', 'password', 'multiline']

function inputKind<T extends 'input' | 'search'>(type: T, kind: PageInputKind): BlockKind<InputBlock & { type: T }> {
  return {
    blank: key => ({ type, key, kind, title: '', value: null, placeholder: '', onChange: null, onSubmit: null }),
    fill: (_, old, given) => ({
      ...old, kind: given.choice('kind', old.kind, [kind, ...INPUT_KINDS]), title: given.text('title', old.title),
      value: given.words('value', old.value), placeholder: given.text('placeholder', old.placeholder),
      onChange: given.handler('onChange', old.onChange), onSubmit: given.handler('onSubmit', old.onSubmit),
    }),
  }
}

/** 上下限写反或者写成一样时，滑块画不出来 */
function ordered(block: SliderBlock): SliderBlock {
  const max = block.max > block.min ? block.max : block.min + 1
  return { ...block, max, value: block.value == null ? null : clamp(block.value, block.min, max) }
}

const controlKinds = {
  button: {
    blank: key => ({ type: 'button', key, items: [] }),
    fill: (reader, old, given) => ({ ...old, items: [reader.button(given, old.items[0])] }),
  },
  buttons: {
    blank: key => ({ type: 'buttons', key, items: [] }),
    fill: (reader, old, given) => ({ ...old, items: reader.buttons(given, old.items) }),
  },
  tabs: {
    blank: key => ({ type: 'tabs', key, options: [], value: null, onChange: null, sticky: false }),
    fill: (reader, old, given) => ({
      ...old, options: reader.options(given, old.options), value: given.primitive('value', old.value),
      onChange: given.handler('onChange', old.onChange), sticky: given.flag('sticky', old.sticky),
    }),
  },
  switch: {
    blank: key => ({ type: 'switch', key, title: '', detail: '', icon: null, value: null, enabled: true, onChange: null }),
    fill: (reader, old, given) => ({
      ...old, title: given.text('title', old.title), detail: given.text('detail', old.detail), icon: reader.icon(given, old.icon),
      value: given.switched('value', old.value), enabled: given.flag('enabled', old.enabled, true),
      onChange: given.handler('onChange', old.onChange),
    }),
  },
  select: {
    blank: key => ({ type: 'select', key, title: '', detail: '', icon: null, options: [], value: null, enabled: true, onChange: null }),
    fill: (reader, old, given) => ({
      ...old, title: given.text('title', old.title), detail: given.text('detail', old.detail), icon: reader.icon(given, old.icon),
      options: reader.options(given, old.options), value: given.primitive('value', old.value),
      enabled: given.flag('enabled', old.enabled, true), onChange: given.handler('onChange', old.onChange),
    }),
  },
  slider: {
    blank: key => ({
      type: 'slider', key, title: '', detail: '', value: null, min: 0, max: 1, step: 0, unit: '', enabled: true, onChange: null,
    }),
    fill: (_, old, given) => ordered({
      ...old, title: given.text('title', old.title), detail: given.text('detail', old.detail), value: given.position('value', old.value),
      min: given.number('min', old.min), max: given.number('max', old.max, 1), step: Math.max(0, given.number('step', old.step)),
      unit: given.text('unit', old.unit, MAX_UNIT_CHARS), enabled: given.flag('enabled', old.enabled, true),
      onChange: given.handler('onChange', old.onChange),
    }),
  },
} satisfies BlockKinds<'button' | 'buttons' | 'tabs' | 'switch' | 'select' | 'slider'>

const KINDS = new Map(Object.entries({
  ...contentKinds, ...listKinds, ...controlKinds, ...layoutKinds,
  covers: coverKind('covers'), playlists: coverKind('playlists'),
  input: inputKind('input', 'text'), search: inputKind('search', 'search'),
})) as unknown as Map<string, BlockKind<PageBlock>>

export const kindOf = (type: string): BlockKind<PageBlock> | null => KINDS.get(type) ?? null
