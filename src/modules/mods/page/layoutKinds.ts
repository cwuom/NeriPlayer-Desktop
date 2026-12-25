// 自由排版和图文混排的几种内容块。次数和大小都有上限
import { clamp, isFields, listOf, numberOf, type Fields } from '../read'
import { BlockFields, LONG_CHARS } from './fields'
import type { BlockKinds } from './kinds'
import { parseMarkdown } from './markdown'
import type { ChartBlock, PageCoverShape, PagerPage, PageSpan, PageTextLook, TextBlock, ViewBlock } from './model'
import type { BlockReader } from './reader'
import { MAX_SIDE, PLAIN_STYLE, readAlign } from './styles'
import { pickedOf } from './values'

const SHAPES: readonly PageCoverShape[] = ['square', 'round', 'wide']
const TEXT_STYLES: readonly TextBlock['style'][] = ['body', 'title', 'caption', 'code']
const CHART_KINDS: readonly ChartBlock['kind'][] = ['line', 'area', 'donut']
const LAYOUTS: readonly ViewBlock['layout'][] = ['column', 'row', 'stack', 'flow']
const MAX_FACTS = 8
const MAX_HERO_BUTTONS = 6
const MAX_PAGES = 20
const MAX_COLUMNS = 8
const MAX_SERIES = 6
const MAX_SLICES = 24
const MAX_POINTS = 400
const MAX_SPANS = 200
const MAX_UNIT_CHARS = 16

const PLAIN_LOOK: PageTextLook = { size: null, weight: null, color: null, align: null, lines: 0 }
const limited = (value: number | null, low: number, high: number): number | null => (value == null ? null : clamp(value, low, high))

const readLook = (reader: BlockReader, old: PageTextLook, given: BlockFields): PageTextLook => ({
  size: limited(given.position('size', old.size), 8, 96),
  weight: limited(given.position('weight', old.weight), 100, 900),
  color: reader.colorIn(given, old.color),
  align: given.read('align', old.align, null, readAlign),
  lines: clamp(Math.trunc(given.number('lines', old.lines)), 0, 200),
})

const readSpan = (reader: BlockReader, given: BlockFields): PageSpan => ({
  text: given.text('text', given.text('title'), LONG_CHARS),
  bold: given.flag('bold', false),
  italic: given.flag('italic', false),
  underline: given.flag('underline', false),
  strike: given.flag('strike', false),
  code: given.flag('code', false),
  color: reader.color(given.get('color')),
  size: limited(given.position('size', null), 8, 96),
  url: given.web('url'),
  action: reader.action(given, null),
})

/** `style` 写成一个名字时是文字的样子，写成对象时是这一块的大小和底色，里面的 `text` 才是文字的样子 */
function readTextStyle(given: BlockFields, old: TextBlock['style']): TextBlock['style'] {
  const style = given.get('style')
  return isFields(style) ? new BlockFields(style).choice('text', old, TEXT_STYLES) : given.choice('style', old, TEXT_STYLES)
}

function readRich(reader: BlockReader, old: TextBlock, given: BlockFields, text: string, markdown: boolean): TextBlock['rich'] {
  if (given.has('spans')) {
    const spans = given.items('spans')?.slice(0, MAX_SPANS).map(span => readSpan(reader, span)) ?? []
    return spans.length ? [{ kind: 'body', spans, level: 0, marker: '' }] : []
  }
  if (!given.has('text') && !given.has('markdown')) return old.rich
  return markdown ? parseMarkdown(text) : []
}

function fillText(reader: BlockReader, old: TextBlock, given: BlockFields): TextBlock {
  const markdown = given.flag('markdown', old.markdown)
  const text = given.text('text', old.text, LONG_CHARS)
  const rich = readRich(reader, old, given, text, markdown)
  const spoken = given.has('spans') && rich.length ? rich[0].spans.map(span => span.text).join('') : text
  return {
    ...old, text: spoken, markdown, rich, style: readTextStyle(given, old.style),
    centered: given.flag('centered', old.centered), selectable: given.flag('selectable', old.selectable),
    look: readLook(reader, old.look, given), box: reader.style(given, old.box),
  }
}

/** 标签的编号就是它的值，没写时按顺序补 */
function readPages(reader: BlockReader, holder: string, values: readonly Fields[]): PagerPage[] {
  if (values.length > MAX_PAGES) reader.note(`a pager holds up to ${MAX_PAGES} pages`)
  const pages = new Map<PagerPage['option']['value'], PagerPage>()
  values.slice(0, MAX_PAGES).forEach((value, index) => {
    const given = new BlockFields(value)
    const id = given.primitive('id', null) ?? String(index)
    const key = `${holder}/${id}`
    if (pages.has(id)) return
    pages.set(id, {
      key, option: { value: id, title: given.text('title', String(id)), icon: reader.icon(given, null) }, blocks: reader.inside(key, value.blocks),
    })
  })
  return [...pages.values()]
}

/** 缺的点补成 0，横轴才对得上 */
const numbersOf = (value: unknown): number[] => listOf(value).slice(0, MAX_POINTS).map(one => numberOf(one) ?? 0)

const fillChart = (reader: BlockReader, old: ChartBlock, given: BlockFields): ChartBlock => ({
  ...old,
  kind: given.choice('kind', old.kind, CHART_KINDS),
  series: given.items('series')?.slice(0, MAX_SERIES).map(line => ({
    title: line.text('title'), values: numbersOf(line.get('values')), color: reader.color(line.get('color')),
  })) ?? old.series,
  slices: given.items('items')?.slice(0, MAX_SLICES).map(slice => ({
    title: slice.text('title'), value: Math.max(0, slice.number('value', 0)), label: slice.text('label'), color: reader.color(slice.get('color')),
  })) ?? old.slices,
  labels: given.texts('labels', old.labels, MAX_POINTS),
  height: clamp(given.number('height', old.height, 180), 80, 480),
  min: given.position('min', old.min),
  max: given.position('max', old.max),
  unit: given.text('unit', old.unit, MAX_UNIT_CHARS),
  legend: given.flag('legend', old.legend, true),
  center: given.text('center', old.center),
})

export const layoutKinds: BlockKinds<'text' | 'hero' | 'chips' | 'pager' | 'grid' | 'chart' | 'icon' | 'view'> = {
  text: {
    blank: key => ({
      type: 'text', key, text: '', style: 'body', centered: false, selectable: false, markdown: false, rich: [], look: PLAIN_LOOK, box: PLAIN_STYLE,
    }),
    fill: fillText,
  },
  hero: {
    blank: key => ({
      type: 'hero', key, title: '', detail: '', facts: [], description: '', cover: null, backdrop: null, icon: null, shape: 'square', buttons: [],
    }),
    fill: (reader, old, given) => ({
      ...old, title: given.text('title', old.title), detail: given.text('detail', old.detail), facts: given.texts('facts', old.facts, MAX_FACTS),
      description: given.text('description', old.description, LONG_CHARS),
      cover: given.has('coverUrl') ? reader.picture(given.get('coverUrl')) : old.cover,
      backdrop: given.has('backdropUrl') ? reader.picture(given.get('backdropUrl')) : old.backdrop,
      icon: reader.icon(given, old.icon), shape: given.choice('shape', old.shape, SHAPES),
      buttons: reader.buttons(given, old.buttons, MAX_HERO_BUTTONS, 'buttons'),
    }),
  },
  chips: {
    blank: key => ({ type: 'chips', key, options: [], multiple: false, picked: null, wrap: false, onChange: null, sticky: false }),
    fill: (reader, old, given) => ({
      ...old, options: reader.options(given, old.options), multiple: given.flag('multiple', old.multiple), wrap: given.flag('wrap', old.wrap),
      picked: given.read('value', old.picked, null, value => (value === null ? null : pickedOf(value).slice(0, MAX_PAGES))),
      onChange: given.handler('onChange', old.onChange), sticky: given.flag('sticky', old.sticky),
    }),
  },
  pager: {
    blank: key => ({ type: 'pager', key, pages: [], value: null, onChange: null, sticky: false }),
    fill: (reader, old, given) => {
      const pages = given.list('pages')
      return {
        ...old, pages: pages ? readPages(reader, old.key, pages) : old.pages, value: given.primitive('value', old.value),
        onChange: given.handler('onChange', old.onChange), sticky: given.flag('sticky', old.sticky),
      }
    },
  },
  grid: {
    blank: key => ({ type: 'grid', key, inside: [], columns: 0, minWidth: 160, gap: 12 }),
    fill: (reader, old, given) => ({
      ...old, inside: given.has('items') ? reader.inside(old.key, given.get('items')) : old.inside,
      columns: clamp(Math.trunc(given.number('columns', old.columns)), 0, MAX_COLUMNS),
      minWidth: clamp(given.number('minWidth', old.minWidth, 160), 48, MAX_SIDE), gap: clamp(given.number('gap', old.gap), 0, 200),
    }),
  },
  chart: {
    blank: key => ({
      type: 'chart', key, kind: 'line', series: [], slices: [], labels: [], height: 180, min: null, max: null, unit: '', legend: true, center: '',
    }),
    fill: fillChart,
  },
  icon: {
    blank: key => ({ type: 'icon', key, icon: null, size: 24, color: null, title: '', action: null, box: PLAIN_STYLE }),
    fill: (reader, old, given) => ({
      ...old, icon: reader.icon(given, old.icon), size: clamp(given.number('size', old.size, 24), 8, 240), color: reader.colorIn(given, old.color),
      title: given.text('title', old.title), action: reader.action(given, old.action), box: reader.style(given, old.box),
    }),
  },
  view: {
    blank: key => ({
      type: 'view', key, layout: 'column', style: PLAIN_STYLE, inside: [], action: null, longAction: null, title: '',
      animate: false, bleed: false, scroll: false,
    }),
    fill: (reader, old, given) => ({
      ...old, layout: given.choice('layout', old.layout, LAYOUTS), style: reader.style(given, old.style),
      inside: given.has('items') ? reader.inside(old.key, given.get('items')) : old.inside,
      action: reader.action(given, old.action), longAction: reader.longAction(given, old.longAction), title: given.text('title', old.title),
      animate: given.flag('animate', old.animate), bleed: given.flag('bleed', old.bleed), scroll: given.flag('scroll', old.scroll),
    }),
  },
}
