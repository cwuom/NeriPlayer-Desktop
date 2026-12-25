// 内容块可以一层装一层。编号在一页里不重复，所以不管装在哪一层都找得到
import type { CoversBlock, HolderBlock, ListBlock, PageBlock, PagedBlock, PagerPage, SongsBlock } from './model'

const HOLDERS = new Set<PageBlock['type']>(['pager', 'grid', 'view'])
const PAGED = new Set<PageBlock['type']>(['list', 'songs', 'covers', 'playlists'])

export const isHolder = (block: PageBlock): block is HolderBlock => HOLDERS.has(block.type)
export const isPaged = (block: PageBlock): block is PagedBlock => PAGED.has(block.type)

export const insideOf = (block: HolderBlock): PageBlock[] =>
  (block.type === 'pager' ? block.pages.flatMap(page => page.blocks) : block.inside)

const sameItems = <T>(before: readonly T[], after: readonly T[]): boolean =>
  before.length === after.length && after.every((item, index) => item === before[index])

/** 没有变的部分还是原来的对象，画的时候就能跳过 */
function mapped<T>(items: T[], change: (item: T) => T): T[] {
  const next = items.map(change)
  return sameItems(items, next) ? items : next
}

type Change = (blocks: PageBlock[]) => PageBlock[]

function withPages(pages: PagerPage[], change: Change): PagerPage[] {
  return mapped(pages, page => {
    const blocks = change(page.blocks)
    return blocks === page.blocks ? page : { ...page, blocks }
  })
}

export function withInside<T extends HolderBlock>(block: T, change: Change): T {
  if (block.type === 'pager') {
    const pages = withPages(block.pages, change)
    return pages === block.pages ? block : { ...block, pages }
  }
  const inside = change(block.inside)
  return inside === block.inside ? block : { ...block, inside }
}

/** 连同装在里面的，按画出来的先后 */
export const everyBlock = (blocks: readonly PageBlock[]): PageBlock[] =>
  blocks.flatMap(block => (isHolder(block) ? [block, ...everyBlock(insideOf(block))] : [block]))

export function findBlock(blocks: readonly PageBlock[], key: string): PageBlock | null {
  for (const block of blocks) {
    if (block.key === key) return block
    const found = isHolder(block) ? findBlock(insideOf(block), key) : null
    if (found) return found
  }
  return null
}

/** 只换掉 `key` 那一块，没有它时返回原来的列表 */
export const replaceBlock = (blocks: PageBlock[], key: string, change: (block: PageBlock) => PageBlock): PageBlock[] =>
  mapped(blocks, block => {
    if (block.key === key) return change(block)
    return isHolder(block) ? withInside(block, inside => replaceBlock(inside, key, change)) : block
  })

/** 每一块都看一遍，先里面后外面 */
export const changeEvery = (blocks: PageBlock[], change: (block: PageBlock) => PageBlock): PageBlock[] =>
  mapped(blocks, block => change(isHolder(block) ? withInside(block, inside => changeEvery(inside, change)) : block))

/** `block` 和它里面的以外，这一页还用掉了哪些编号 */
export function keysBeside(blocks: readonly PageBlock[], block: PageBlock): Set<string> {
  if (!isHolder(block)) return new Set()
  const own = new Set(everyBlock(insideOf(block)).map(one => one.key))
  return new Set(everyBlock(blocks).map(one => one.key).filter(key => !own.has(key)))
}

const MAX_CARD_BLOCKS = 4
const MAX_CARD_ROWS = 5
const MAX_CARD_GRID = 6
const MAX_CARD_SHELF = 20
/** 分页时最多放几首，再往后很少有人翻得到 */
export const MAX_PAGED_SONGS = 28

/** 一首接一首往下排 */
export const isPlainSongs = (block: SongsBlock): boolean => block.rows === 0 && !block.paged

const shortest = {
  list: (block: ListBlock): ListBlock => ({ ...block, items: block.items.slice(0, MAX_CARD_ROWS), paging: null }),
  songs: (block: SongsBlock): SongsBlock =>
    ({ ...block, items: block.items.slice(0, isPlainSongs(block) ? MAX_CARD_ROWS : MAX_CARD_SHELF), paging: null }),
  covers: (block: CoversBlock): CoversBlock =>
    ({ ...block, items: block.items.slice(0, block.grid ? MAX_CARD_GRID : MAX_CARD_SHELF), paging: null }),
}

function shortened(block: PageBlock): PageBlock {
  if (block.type === 'list') return shortest.list(block)
  if (block.type === 'songs') return shortest.songs(block)
  return block.type === 'covers' || block.type === 'playlists' ? shortest.covers(block) : block
}

/** 卡片只放一页开头的几块，每一块也只留前面几项，其余的到整页里看 */
export const cardBlocks = (blocks: PageBlock[]): PageBlock[] => changeEvery(blocks.slice(0, MAX_CARD_BLOCKS), shortened)
