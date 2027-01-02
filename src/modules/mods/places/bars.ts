// 模组放在应用各处的入口。只看它登记过什么，不启动脚本；关掉模组或者收回权限以后当场就没了
import type { InstalledMod, ModIcon, ModPageSpec, ModPageTarget, ModPermissionId } from '../types'
import { isFields, type Fields } from '../read'

export interface PlacedButton {
  modId: string
  modName: string
  id: string
  title: string
  icon: ModIcon | null
  /** 空文字只是一个点 */
  badge: string | null
  page: ModPageTarget | null
}

export interface PlacedCard { modId: string, modName: string, modIcon: string, id: string, title: string | null, page: ModPageTarget }

export interface PlacedTab {
  modId: string
  id: string
  title: string
  icon: ModIcon | null
  page: ModPageTarget
  /** 占着自己音源的那个标签，每处只有一个 */
  source: boolean
}

const MAX_PER_MOD = 4
const MAX_CARDS_PER_MOD = 2
const MAX_TITLE = 40

const allows = (mod: InstalledMod, permission: ModPermissionId): boolean => mod.running && mod.allowed.includes(permission)
const inBars = (mods: readonly InstalledMod[]): InstalledMod[] => mods.filter(mod => allows(mod, 'ui.bar'))

/** 能打开的页面 */
export const openablePages = (mod: InstalledMod): ModPageSpec[] => (allows(mod, 'ui.page') ? mod.contributions.pages : [])
/** 模组详情里列出来的，标了隐藏的不在里面 */
export const listedPages = (mod: InstalledMod): ModPageSpec[] => openablePages(mod).filter(page => !page.hidden)
export const pageSpecOf = (mod: InstalledMod | null, page: string): ModPageSpec | null =>
  (mod ? openablePages(mod).find(spec => spec.id === page) ?? null : null)

export function placedButtons(mods: readonly InstalledMod[], place: string): PlacedButton[] {
  return inBars(mods).flatMap(mod => mod.contributions.buttons
    .filter(button => button.place === place && (!button.page || allows(mod, 'ui.page'))).slice(0, MAX_PER_MOD)
    .map(({ id, title, icon, badge, page }) => (
      { modId: mod.manifest.id, modName: mod.manifest.name, id, title: title.slice(0, MAX_TITLE), icon, badge, page }
    )))
}

/** 音源没有权限时它的标签也不在，这时页面自己占一个标签 */
const showsSource = (mod: InstalledMod): boolean => !!mod.contributions.source && allows(mod, 'source')

export function placedTabs(mods: readonly InstalledMod[], place: string): PlacedTab[] {
  return inBars(mods).flatMap((mod) => {
    const wanted = mod.contributions.tabs.filter(tab => tab.place === place).slice(0, MAX_PER_MOD)
      .flatMap(tab => { const spec = pageSpecOf(mod, tab.page.page); return spec ? [{ tab, spec }] : [] })
    const own = showsSource(mod) ? wanted.find(({ tab }) => tab.source)?.tab : undefined
    return wanted.map(({ tab, spec }) => ({
      modId: mod.manifest.id, id: tab.id, title: (tab.title ?? spec.title).slice(0, MAX_TITLE), icon: tab.icon ?? spec.icon,
      page: tab.page, source: tab === own,
    }))
  })
}

/** 应用自己的卡片位置写作 `playlist`，顶栏写作 `playlist.top`，两种都认 */
const cardPlace = (place: string): string => place.replace(/\.top$/, '')

export function placedCards(mods: readonly InstalledMod[], place: string): PlacedCard[] {
  return inBars(mods).flatMap(mod => mod.contributions.cards
    .filter(card => card.place === cardPlace(place) && pageSpecOf(mod, card.page.page)).slice(0, MAX_CARDS_PER_MOD)
    .map(({ id, title, page }) => ({
      modId: mod.manifest.id, modName: mod.manifest.name, modIcon: mod.manifest.icon, id, title: title?.slice(0, MAX_TITLE) ?? null, page,
    })))
}

/** 按钮和卡片正待在谁的页面上：歌单、专辑、歌手，或者正在放的那首歌 */
export interface PlaceSubject { kind: string, value: Fields }

export function subjectOf(place: string, value: unknown): PlaceSubject | null {
  const kind = cardPlace(place)
  return isFields(value) ? { kind: kind === 'player' ? 'song' : kind, value } : null
}

/** 模组自己写的参数优先 */
export const targetAbout = (target: ModPageTarget, subject: PlaceSubject | null): ModPageTarget =>
  (!subject || target.playlist ? target : { ...target, params: { [subject.kind]: subject.value, ...target.params } })

/** 点了没有写页面的按钮时交给脚本的 */
export const buttonInput = (subject: PlaceSubject | null): Fields | null =>
  (subject ? { target: subject.kind, [subject.kind]: subject.value } : null)

/** 最多露出 `shown` 个，再多就把后面的收进菜单，应用自己的按钮不会被挤走 */
export function splitButtons<T>(buttons: readonly T[], shown: number): { visible: T[], rest: T[] } {
  const fits = buttons.length <= shown ? buttons.length : Math.max(0, shown - 1)
  return { visible: buttons.slice(0, fits), rest: buttons.slice(fits) }
}
