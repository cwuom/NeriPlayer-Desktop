// 一页里的内容块读好以后的样子。画的时候只看这里，不再碰脚本写的原文
import type { TrackInfo } from '@/types/track'
import type { ModIcon, ModPageTarget } from '../types'
import type { PageColor, PageGradient, ViewStyle } from './styles'

export type PagePrimitive = string | number | boolean
/** 控件的值，多选时是一组 */
export type PageValue = PagePrimitive | PagePrimitive[] | null

/** 点了以后做什么。`open` 由应用直接打开，不用等脚本；`run` 是留在脚本里的函数的编号 */
export interface PageAction { run: number | null, open: ModPageTarget | null }

export type PageButtonStyle = 'tonal' | 'primary' | 'outline' | 'text' | 'danger'

export interface PageButton {
  title: string
  icon: ModIcon | null
  style: PageButtonStyle
  enabled: boolean
  action: PageAction | null
}

/** 几选一里的一项，`value` 原样交还给脚本 */
export interface PageOption { value: PagePrimitive, title: string, icon: ModIcon | null }

/** 还有下一页。`run` 取第 `next` 页，`failed` 时要由用户点重试 */
export interface PagePaging { run: number, next: number, failed: boolean }

/** `key` 在一页里不重复，内容换过以后同一块还是同一个 */
interface BlockOf<T extends string> { type: T, key: string }

export interface HeadingBlock extends BlockOf<'heading'> {
  text: string
  detail: string
  button: PageButton | null
  sticky: boolean
  action: PageAction | null
}

/** 一段样子相同的文字。`url` 是网页，打开以前应用会把完整地址给用户看 */
export interface PageSpan {
  text: string
  bold: boolean
  italic: boolean
  underline: boolean
  strike: boolean
  code: boolean
  color: PageColor | null
  size: number | null
  url: string | null
  action: PageAction | null
}

/** `level` 是标题的级别或者列表缩进了几层，`marker` 是列表前面的圆点或者序号 */
export interface PageParagraph {
  kind: 'body' | 'heading' | 'item' | 'quote' | 'code'
  spans: PageSpan[]
  level: number
  marker: string
}

/** 没写的跟着 `style` 走。`lines` 是最多几行，0 是不限 */
export interface PageTextLook {
  size: number | null
  weight: number | null
  color: PageColor | null
  align: 'start' | 'center' | 'end' | null
  lines: number
}

/** `rich` 有内容时按它画，`text` 是同样的话去掉了样式 */
export interface TextBlock extends BlockOf<'text'> {
  text: string
  style: 'body' | 'title' | 'caption' | 'code'
  centered: boolean
  selectable: boolean
  markdown: boolean
  rich: PageParagraph[]
  look: PageTextLook
  box: ViewStyle
}

export type PageTone = 'info' | 'success' | 'warning' | 'error'
export interface NoteBlock extends BlockOf<'note'> { title: string, text: string, tone: PageTone, button: PageButton | null }

/** `ratio` 是宽除以高，图还没下载好时先按它留出位置 */
export interface ImageBlock extends BlockOf<'image'> {
  url: string | null
  ratio: number
  caption: string
  action: PageAction | null
  box: ViewStyle
}

/** 一行按钮。写成单个 `button` 时只有一个 */
export interface ButtonsBlock extends BlockOf<'button' | 'buttons'> { items: PageButton[] }

export interface PageSwipe { start: PageButton | null, end: PageButton | null }

/** `buttons` 直接露在右边，`menu` 收在三个点里 */
export interface PageRow {
  key: string
  title: string
  detail: string
  icon: ModIcon | null
  cover: string | null
  value: string
  danger: boolean
  enabled: boolean
  action: PageAction | null
  menu: PageButton[]
  buttons: PageButton[]
  swipe: PageSwipe | null
}

export interface ListBlock extends BlockOf<'list'> { items: PageRow[], paging: PagePaging | null }

/** 点一首就从那一首开始放这一组，写了 `action` 就交给脚本。`rows` 大于 0 时几行一列横着排，`paged` 是四首一页 */
export interface SongsBlock extends BlockOf<'songs'> {
  items: TrackInfo[]
  numbered: boolean
  action: PageAction | null
  paging: PagePaging | null
  rows: number
  paged: boolean
}

export type PageCoverShape = 'square' | 'round' | 'wide'
/** `count` 是歌单里有几首歌。`badge` 是封面角上的小字，`overlay` 是盖在封面上单独点的按钮 */
export interface PageCover {
  key: string
  title: string
  detail: string
  count: number | null
  cover: string | null
  icon: ModIcon | null
  action: PageAction | null
  badge: string
  overlay: PageButton | null
}

export interface CoversBlock extends BlockOf<'covers' | 'playlists'> {
  items: PageCover[]
  grid: boolean
  shape: PageCoverShape
  paging: PagePaging | null
  rows: number
}

export interface PageStat { title: string, value: string, detail: string, icon: ModIcon | null }
export interface StatsBlock extends BlockOf<'stats'> { items: PageStat[] }
export interface PageBar { title: string, value: number, label: string }
/** `max` 是满格的数值，没写时按最大的一条 */
export interface BarsBlock extends BlockOf<'bars'> { items: PageBar[], max: number }
/** `value` 从 0 到 1，为空时表示不知道还要多久 */
export interface ProgressBlock extends BlockOf<'progress'> { title: string, detail: string, value: number | null }
export type DividerBlock = BlockOf<'divider'>
export interface SpaceBlock extends BlockOf<'space'> { size: number }
export interface EmptyBlock extends BlockOf<'empty'> { title: string, detail: string, icon: ModIcon | null, button: PageButton | null }

export interface TabsBlock extends BlockOf<'tabs'> {
  options: PageOption[]
  value: PagePrimitive | null
  onChange: number | null
  sticky: boolean
}

export type PageInputKind = 'text' | 'search' | 'number' | 'password' | 'multiline'
/** `onChange` 在停下来以后才通知。`value` 为空时填了什么都留着 */
export interface InputBlock extends BlockOf<'input' | 'search'> {
  kind: PageInputKind
  title: string
  value: string | null
  placeholder: string
  onChange: number | null
  onSubmit: number | null
}

interface ControlBlock { title: string, detail: string, enabled: boolean, onChange: number | null }
export interface SwitchBlock extends BlockOf<'switch'>, ControlBlock { icon: ModIcon | null, value: boolean | null }
export interface SelectBlock extends BlockOf<'select'>, ControlBlock {
  icon: ModIcon | null
  options: PageOption[]
  value: PagePrimitive | null
}
export interface SliderBlock extends BlockOf<'slider'>, ControlBlock {
  value: number | null
  min: number
  max: number
  step: number
  unit: string
}

export interface HeroBlock extends BlockOf<'hero'> {
  title: string
  detail: string
  facts: string[]
  description: string
  cover: string | null
  backdrop: string | null
  icon: ModIcon | null
  shape: PageCoverShape
  buttons: PageButton[]
}

export interface ChipsBlock extends BlockOf<'chips'> {
  options: PageOption[]
  multiple: boolean
  wrap: boolean
  picked: PagePrimitive[] | null
  onChange: number | null
  sticky: boolean
}

export interface PagerPage { key: string, option: PageOption, blocks: PageBlock[] }
export interface PagerBlock extends BlockOf<'pager'> {
  pages: PagerPage[]
  value: PagePrimitive | null
  onChange: number | null
  sticky: boolean
}

/** `columns` 为 0 时按 `minWidth` 算放得下几列 */
export interface GridBlock extends BlockOf<'grid'> { inside: PageBlock[], columns: number, minWidth: number, gap: number }

export interface ChartSeries { title: string, values: number[], color: PageColor | null }
export interface ChartSlice { title: string, value: number, label: string, color: PageColor | null }
export interface ChartBlock extends BlockOf<'chart'> {
  kind: 'line' | 'area' | 'donut'
  series: ChartSeries[]
  slices: ChartSlice[]
  labels: string[]
  height: number
  min: number | null
  max: number | null
  unit: string
  legend: boolean
  center: string
}

export interface IconBlock extends BlockOf<'icon'> {
  icon: ModIcon | null
  size: number
  color: PageColor | null
  title: string
  action: PageAction | null
  box: ViewStyle
}

export interface ViewBlock extends BlockOf<'view'> {
  layout: 'column' | 'row' | 'stack' | 'flow'
  style: ViewStyle
  inside: PageBlock[]
  action: PageAction | null
  longAction: PageAction | null
  title: string
  animate: boolean
  bleed: boolean
  scroll: boolean
}

/** 能接着往下翻的列表 */
export type PagedBlock = ListBlock | SongsBlock | CoversBlock
/** 用户能改的控件 */
export type ValueBlock = TabsBlock | InputBlock | SwitchBlock | SelectBlock | SliderBlock | ChipsBlock | PagerBlock
/** 里面还装着别的内容块 */
export type HolderBlock = PagerBlock | GridBlock | ViewBlock

export type PageBlock =
  | HeadingBlock | TextBlock | NoteBlock | ImageBlock | ButtonsBlock | StatsBlock | BarsBlock | ProgressBlock
  | DividerBlock | SpaceBlock | EmptyBlock | HeroBlock | ChartBlock | IconBlock
  | PagedBlock | ValueBlock | HolderBlock

type WithType<B, T> = B extends { type: infer K } ? T extends K ? B & { type: T } : never : never
/** 写着 `type` 的那一种 */
export type BlockByType<T extends PageBlock['type']> = WithType<PageBlock, T>

export type { PageColor, PageGradient, ViewStyle }
