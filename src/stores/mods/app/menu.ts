// 右键菜单里模组加的操作。没有装模组时什么也不算
import { tapMod } from '@/modules/mods/api'
import { collectionOf } from '@/modules/mods/app/collections'
import { asPlace, menuEntries, type MenuSubject } from '@/modules/mods/app/menu'
import { buttonInput } from '@/modules/mods/places/bars'
import type { ModIcon } from '@/modules/mods/types'
import type { PlaylistFavoriteTarget } from '@/modules/library/playlistFavorite'
import type { TrackInfo } from '@/types/track'
import type { MenuCollection } from '@/utils/collectionLinks'
import { createContextMenuItem, createContextMenuSeparator, type ContextMenuItem } from '@/utils/contextMenu'
import { useModsStore } from '../index'
import { modSourceOf, publicCover, shareSong, shareSongs } from '../songs'

export type { MenuSubject } from '@/modules/mods/app/menu'

const MAX_SONGS = 5_000

export const songSubject = (track: TrackInfo): MenuSubject => ({ kind: 'song', sources: [modSourceOf(track)], value: () => shareSong(track) })

/** 选中的几首歌 */
export const songsSubject = (tracks: readonly TrackInfo[]): MenuSubject => ({
  kind: 'songs', sources: [...new Set(tracks.map(modSourceOf))], value: () => shareSongs(tracks.slice(0, MAX_SONGS)),
})

/** 自建服务器的封面地址里带着登录信息，不能交出去 */
const cover = ({ platform, coverUrl }: MenuCollection): string | null => (platform === 'server' ? null : publicCover(coverUrl ?? ''))

export function collectionSubject(given: MenuCollection | null | undefined, favorite?: PlaylistFavoriteTarget | null): MenuSubject | null {
  const collection = given ?? collectionOf(favorite)
  if (!collection) return null
  const { platform, kind, id, title, creator, songCount } = collection
  const coverUrl = cover(collection)
  return {
    kind, sources: [platform],
    value: () => ({
      platform, kind, id, title, ...(coverUrl ? { coverUrl } : {}), ...(creator?.trim() ? { creator } : {}),
      ...(songCount === undefined ? {} : { songCount }),
    }),
  }
}

/** 接在应用自己的后面，每一项下面写明是哪个模组加的 */
export function modMenuItems(subject: MenuSubject | null): ContextMenuItem[] {
  const { running } = useModsStore()
  if (!subject || !running.length) return []
  const items = menuEntries(running, subject).map(({ key, title, modName }) => createContextMenuItem(title, { id: key, icon: 'extension', note: modName }))
  return items.length ? [createContextMenuSeparator('mods'), ...items] : []
}

const entryOf = (key: string, subject: MenuSubject) => menuEntries(useModsStore().running, subject).find(entry => entry.key === key)

export const modMenuIcon = (key: string | undefined, subject: MenuSubject | null): ModIcon | null =>
  (key && subject && entryOf(key, subject)?.icon) || null

async function run(modId: string, itemId: string, subject: MenuSubject): Promise<void> {
  try {
    await tapMod(modId, `menu.${itemId}`, buttonInput(asPlace(subject)))
  } catch (error) {
    const { tellPressFailure } = await import('../screen/pages')
    tellPressFailure(modId, error)
  }
}

/** 点的是模组的操作时去做，返回 false 说明是应用自己的 */
export function runModMenuItem(key: string | undefined, subject: MenuSubject | null): boolean {
  if (!key?.startsWith('mod/')) return false
  const entry = subject && entryOf(key, subject)
  // 菜单开着的时候模组可能已经关掉了
  if (entry) void run(entry.modId, entry.itemId, subject)
  return true
}
