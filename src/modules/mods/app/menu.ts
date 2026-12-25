// 模组加在歌曲和歌单菜单里的操作
import type { PlaceSubject } from '../places/bars'
import type { InstalledMod, ModIcon } from '../types'

/** 菜单说的是哪首歌、哪几首歌或者哪个歌单，`sources` 是里面的内容来自哪些平台或模组 */
export interface MenuSubject {
  kind: 'song' | 'songs' | 'playlist' | 'album' | 'artist'
  sources: readonly string[]
  /** 真的点了才准备交给脚本的内容 */
  value: () => unknown
}

export interface ModMenuEntry { key: string, modId: string, modName: string, itemId: string, title: string, icon: ModIcon | null }

type MenuItem = InstalledMod['contributions']['menu'][number]

/** 没有写来源的，哪里的歌都能用 */
function applies(item: MenuItem, { kind, sources }: MenuSubject): boolean {
  if (!item.targets.includes(kind)) return false
  return !item.sources.length || item.sources.some(source => sources.includes(source))
}

export function menuEntries(mods: readonly InstalledMod[], subject: MenuSubject): ModMenuEntry[] {
  return mods.filter(mod => mod.running && mod.allowed.includes('ui.menu')).flatMap(({ manifest, contributions }) => contributions.menu
    .filter(item => applies(item, subject))
    .map(({ id, title, icon }) => ({ key: `mod/${manifest.id}/${id}`, modId: manifest.id, modName: manifest.name, itemId: id, title, icon })))
}

export const asPlace = ({ kind, value }: MenuSubject): PlaceSubject => ({ kind, value: value() as PlaceSubject['value'] })
