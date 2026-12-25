// 内容块之间留多少空。相邻的控件和列表连成一张卡片，之间没有空隙
import type { PageBlock } from './model'

export interface PageSlot {
  block: PageBlock
  gap: number
  joinsPrevious: boolean
  joinsNext: boolean
  /** 上面是右边空着的标题，翻页按钮可以放在那一行 */
  headed: boolean
}

const PANELS = new Set<PageBlock['type']>(['switch', 'select', 'slider', 'progress', 'bars', 'chart'])

/** 放进卡片里的几种。空的列表不画卡片 */
export function isPanel(block: PageBlock): boolean {
  if (block.type === 'list') return block.items.length > 0
  if (block.type === 'input' || block.type === 'search') return block.kind !== 'search'
  return PANELS.has(block.type)
}

const NARROW: [test: (previous: PageBlock, block: PageBlock) => boolean, gap: number][] = [
  [(previous, block) => block.type === 'space' || previous.type === 'space', 0],
  [(_, block) => block.type === 'heading', 24],
  [previous => previous.type === 'heading', 8],
  [(previous, block) => block.type === 'divider' || previous.type === 'divider', 16],
]

const gapBetween = (previous: PageBlock | undefined, block: PageBlock): number =>
  (previous ? NARROW.find(([test]) => test(previous, block))?.[1] ?? 12 : 0)

const hasHeading = (previous?: PageBlock): boolean => previous?.type === 'heading' && !previous.button

export function pageSlots(blocks: readonly PageBlock[]): PageSlot[] {
  return blocks.map((block, index) => {
    const [previous, next] = [blocks[index - 1], blocks[index + 1]]
    const joinsPrevious = isPanel(block) && !!previous && isPanel(previous)
    return {
      block, gap: joinsPrevious ? 0 : gapBetween(previous, block), headed: hasHeading(previous),
      joinsPrevious, joinsNext: isPanel(block) && !!next && isPanel(next),
    }
  })
}
