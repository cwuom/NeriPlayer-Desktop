// 首页栏目的顺序与显示（对齐 Android HomeSectionOrder）：栏目分大栏目和里面的小栏目，两层都能排序、隐藏。
// 只存用户改过的部分，以后新增的栏目会接在后面，不需要迁移。
// 这个文件不依赖别的模块，设置的读写和测试脚本都会单独加载它

export const HOME_SECTION_GROUPS = {
  /** 国内模式的大栏目。Android 的「继续播放」在桌面端由侧栏的歌单列表承担，不算首页栏目 */
  domestic: ['radar', 'trending', 'recommended', 'bilibili', 'library'],
  /** 国际化模式的大栏目 */
  international: ['spotlight', 'feed', 'library'],
  // 漫游在每日推荐前面，后面两个歌曲列表才能相邻、在宽窗口里排成一行
  radar: ['private_fm', 'daily_recommend', 'personal_radar', 'radar_playlists'],
  trending: ['top_soaring', 'personalized_new_songs', 'top_hot', 'top_new'],
  recommended: ['personalized', 'daily_resource', 'high_quality', 'hot_playlists', 'acg_playlists'],
  bilibili: ['bili_music_rank', 'bili_music_hot'],
  spotlight: ['youtube_guess', 'youtube_daily'],
  /** 信息流里的内容类型：货架由 YouTube 决定，只能选看哪几类，不能排序 */
  feed: ['track', 'playlist', 'album', 'artist'],
  library: ['recent', 'local_music', 'bili_favorites', 'my_playlists'],
} as const

export type HomeLayoutGroup = keyof typeof HOME_SECTION_GROUPS
export type HomeSectionId = typeof HOME_SECTION_GROUPS[HomeLayoutGroup][number]
export type HomeLayoutMode = 'domestic' | 'international'

export interface HomeLayout {
  /** 只有改过顺序的分组才有条目 */
  order: Partial<Record<HomeLayoutGroup, string[]>>
  hidden: string[]
}

const GROUP_IDS = Object.keys(HOME_SECTION_GROUPS) as HomeLayoutGroup[]
const SECTION_IDS: readonly string[] = [...new Set(GROUP_IDS.flatMap(group => [...HOME_SECTION_GROUPS[group]]))]
/** 侧栏一直列着自己的歌单，首页默认不再重复一遍 */
const DEFAULT_HIDDEN: readonly string[] = ['my_playlists']

export function defaultHomeLayout(): HomeLayout {
  return { order: {}, hidden: [...DEFAULT_HIDDEN] }
}

/** 大栏目下面还有小栏目时返回小栏目所在的分组 */
export function homeChildGroup(id: string): HomeLayoutGroup | null {
  return id !== 'domestic' && id !== 'international' && id in HOME_SECTION_GROUPS ? id as HomeLayoutGroup : null
}

/** 用户排过的在前，其余按默认顺序接在后面；不认得的丢掉 */
function completeOrder(group: HomeLayoutGroup, order: readonly unknown[]): string[] {
  const defaults: readonly string[] = HOME_SECTION_GROUPS[group]
  const known = order.filter((id): id is string => typeof id === 'string' && defaults.includes(id))
  return [...new Set([...known, ...defaults])]
}

function sameOrder(left: readonly string[], right: readonly string[]): boolean {
  return left.length === right.length && left.every((id, index) => id === right[index])
}

function withOrder(layout: HomeLayout, group: HomeLayoutGroup, order: readonly unknown[]): HomeLayout {
  const complete = completeOrder(group, order)
  const next = { ...layout.order }
  if (sameOrder(complete, HOME_SECTION_GROUPS[group])) delete next[group]
  else next[group] = complete
  return { ...layout, order: next }
}

/** 读入的内容按固定的分组顺序重建，和后端存的比较时不会因为键的先后不同而被当成改动 */
export function normalizeHomeLayout(value: unknown): HomeLayout {
  if (value === null || typeof value !== 'object') return defaultHomeLayout()
  const { order, hidden } = value as { order?: unknown; hidden?: unknown }
  const orders = (order !== null && typeof order === 'object' ? order : {}) as Record<string, unknown>
  const base: HomeLayout = {
    order: {},
    hidden: Array.isArray(hidden) ? SECTION_IDS.filter(id => hidden.includes(id)) : [...DEFAULT_HIDDEN],
  }
  return GROUP_IDS.reduce((layout, group) => {
    const saved = orders[group]
    return Array.isArray(saved) ? withOrder(layout, group, saved) : layout
  }, base)
}

/** 设置里列出的顺序，隐藏的也在内 */
export function homeGroupOrder(layout: HomeLayout, group: HomeLayoutGroup): string[] {
  return completeOrder(group, layout.order[group] ?? [])
}

export function isHomeSectionVisible(layout: HomeLayout, id: string): boolean {
  return !layout.hidden.includes(id)
}

export function visibleHomeSections(layout: HomeLayout, group: HomeLayoutGroup): string[] {
  return homeGroupOrder(layout, group).filter(id => isHomeSectionVisible(layout, id))
}

export function setHomeSectionVisible(layout: HomeLayout, id: string, visible: boolean): HomeLayout {
  const hidden = new Set(layout.hidden)
  if (visible) hidden.delete(id)
  else hidden.add(id)
  return { ...layout, hidden: SECTION_IDS.filter(section => hidden.has(section)) }
}

/** 移到指定位置；位置越界或没有变化时返回 null */
export function moveHomeSection(layout: HomeLayout, group: HomeLayoutGroup, id: string, index: number): HomeLayout | null {
  const order = homeGroupOrder(layout, group)
  const from = order.indexOf(id)
  if (from < 0 || index < 0 || index >= order.length || from === index) return null
  order.splice(from, 1)
  order.splice(index, 0, id)
  return withOrder(layout, group, order)
}

/** 拖到另一行的前面或后面 */
export function dropHomeSection(
  layout: HomeLayout, group: HomeLayoutGroup, id: string, targetId: string, position: 'before' | 'after',
): HomeLayout | null {
  const others = homeGroupOrder(layout, group).filter(section => section !== id)
  const target = others.indexOf(targetId)
  if (target < 0) return null
  return moveHomeSection(layout, group, id, position === 'before' ? target : target + 1)
}

export function isDefaultHomeLayout(layout: HomeLayout): boolean {
  return Object.keys(layout.order).length === 0 && sameOrder(layout.hidden, DEFAULT_HIDDEN)
}
