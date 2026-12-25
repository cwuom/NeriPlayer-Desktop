// 探索页和媒体库里由模组占着的标签：一个音源、一个模组页面，或者洛雪脚本支持的全部平台
import i18n from '@/i18n'
import { LX_HOST, type LxPlatform } from '@/modules/mods/lx/platforms'
import type { ModPage } from '@/modules/mods/source/collections'
import { contentOwnerOf, loginStateOf, offers, sourceNameOf, type ModLoginState } from '@/modules/mods/source/offers'
import type { InstalledMod, ModIcon, ModListKind, ModSourceSpec, ModSourceTag } from '@/modules/mods/types'
import { searchSource } from './catalog'
import { useModsStore } from './index'
import { lxPlatforms, searchLx } from './lx'
import { useModPlacesStore, type ModTab } from './places'

/** 一个标签里可以有几个来源，例如洛雪的几个平台 */
export interface ModSourceEntry {
  id: string
  name: string
  kinds: ModListKind[]
  tags: ModSourceTag[]
  searches: boolean
  explores: boolean
  suggests: boolean
  login: ModLoginState
  account: string | null
  /** 换了账号、更新以后内容都要重新取 */
  owner: string
  modId: string
}

export type ModTabKey = `mod:${string}`

export interface ModSourceTab {
  key: ModTabKey
  title: string
  icon: ModIcon | null
  /** 只有一个模组页面的标签没有来源 */
  entries: ModSourceEntry[]
  page: ModTab | null
}

const LX_NAMES: Record<LxPlatform, string> = {
  tx: 'player.source_qq', kg: 'player.lyric_source_kugou', wy: 'player.source_netease',
}
const LX_ENTRY = new RegExp(`^${LX_HOST.replace('.', '\\.')}/(tx|kg|wy)$`)

const entryOf = (mod: InstalledMod, { kinds, tags }: ModSourceSpec): ModSourceEntry => ({
  id: mod.manifest.id, modId: mod.manifest.id, name: sourceNameOf(mod), kinds, tags,
  searches: offers(mod, 'search'), explores: offers(mod, 'explore'), suggests: offers(mod, 'suggest'),
  login: loginStateOf(mod), account: mod.accountName, owner: contentOwnerOf(mod),
})

const lxEntry = (platform: LxPlatform): ModSourceEntry => ({
  id: `${LX_HOST}/${platform}`, modId: LX_HOST, name: i18n.global.t(LX_NAMES[platform]), kinds: [], tags: [],
  searches: true, explores: false, suggests: false, login: 'ready', account: null, owner: platform,
})

function lxTab(): ModSourceTab[] {
  const entries = lxPlatforms().map(lxEntry)
  return entries.length ? [{ key: `mod:${LX_HOST}`, title: i18n.global.t('mods.kind_lx'), icon: null, entries, page: null }] : []
}

/** 模组可以用自己的页面换掉音源的标签，其余的页面各占一个 */
function withPages(sources: InstalledMod[], pages: ModTab[]): ModSourceTab[] {
  const own = new Map(pages.filter(page => page.source).map(page => [page.modId, page]))
  const tabs = sources.flatMap((mod): ModSourceTab[] => {
    const { manifest: { id }, contributions: { source } } = mod
    const page = own.get(id) ?? null
    own.delete(id)
    return source ? [{ key: `mod:${id}`, title: sourceNameOf(mod), icon: source.icon, entries: [entryOf(mod, source)], page }] : []
  })
  const rest = pages.filter(page => !page.source || own.has(page.modId))
  return [...tabs, ...rest.map((page): ModSourceTab => ({
    key: page.key as ModTabKey, title: page.title, icon: page.icon, entries: [], page,
  }))]
}

const LIBRARY_METHODS = ['playlists', 'savedAlbums', 'savedArtists', 'radio']

export function exploreTabs(): ModSourceTab[] {
  const mods = useModsStore()
  if (!mods.running.length) return []
  const sources = mods.sources.filter(mod => offers(mod, 'search') || offers(mod, 'explore'))
  return [...withPages(sources, useModPlacesStore().tabs('explore')), ...lxTab()]
}

export function libraryTabs(): ModSourceTab[] {
  const mods = useModsStore()
  if (!mods.running.length) return []
  const sources = mods.sources.filter(mod => LIBRARY_METHODS.some(method => offers(mod, method)))
  return withPages(sources, useModPlacesStore().tabs('library'))
}

/** 洛雪的平台只能搜歌，翻到没有新歌为止 */
export async function searchEntry({ id, modId }: ModSourceEntry, query: string, page: number, kind: ModListKind | null): Promise<ModPage> {
  const platform = LX_ENTRY.exec(id)?.[1] as LxPlatform | undefined
  if (!platform) return searchSource(modId, query, page, kind)
  const songs = await searchLx(platform, query, page)
  return { value: { songs, albums: [], artists: [], playlists: [] }, hasMore: songs.length > 0 }
}

/** 路由里的 `mod:<模组>` 或者 `mod:neri.lx/<平台>`，对应哪个标签里的哪个来源 */
export function findTab(tabs: readonly ModSourceTab[], wanted: string): { tab: ModSourceTab, entryId: string | null } | null {
  const [key, platform] = wanted.split('/')
  const tab = tabs.find(item => item.key === wanted) ?? tabs.find(item => item.key === key)
  return tab ? { tab, entryId: platform ? `${LX_HOST}/${platform}` : null } : null
}
