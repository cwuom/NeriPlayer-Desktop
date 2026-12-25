// 把用户排好的栏目切成首页的一行行：相邻的主视觉卡片、相邻的歌曲列表各自并成一行，宽窗口里并排显示
import { visibleHomeSections, homeChildGroup, type HomeLayout, type HomeLayoutMode } from './homeLayout'

/** 栏目当前的呈现方式：feature 是每日推荐、私人漫游这样的大卡片；没有内容、未登录等不该显示的返回 null */
export type HomeSectionShape = 'songs' | 'shelf' | 'feature' | null

export interface HomeBlock {
  key: string
  shape: Exclude<HomeSectionShape, null>
  sections: string[]
}

/** 每个大栏目各自排版，不同大栏目的列表不会混在一行 */
export function packHomeRows(sections: readonly string[], shapeOf: (id: string) => HomeSectionShape): HomeBlock[] {
  const blocks: HomeBlock[] = []
  for (const id of sections) {
    const shape = shapeOf(id)
    if (!shape) continue
    const last = blocks[blocks.length - 1]
    if (shape !== 'shelf' && last?.shape === shape) last.sections.push(id)
    else blocks.push({ key: id, shape, sections: [id] })
  }
  return blocks
}

/**
 * expand 给出内容由服务端决定的大栏目（YouTube 信息流）里的实际栏目，其余用固定的小栏目；
 * arrange 是模组给大栏目另排的先后
 */
export function buildHomeBlocks(
  layout: HomeLayout,
  mode: HomeLayoutMode,
  shapeOf: (id: string) => HomeSectionShape,
  expand: (major: string) => readonly string[] | null = () => null,
  arrange: (majors: string[]) => string[] = majors => majors,
): HomeBlock[] {
  return arrange(visibleHomeSections(layout, mode)).flatMap((major) => {
    const group = homeChildGroup(major)
    return packHomeRows(expand(major) ?? (group ? visibleHomeSections(layout, group) : [major]), shapeOf)
  })
}
