// 浏览模组音源：搜索、推荐、账号里的内容和歌单，还有贴进来的链接
import { callMod } from '@/modules/mods/api'
import { ModFailure } from '@/modules/mods/failure'
import { fieldsOf, isFields, textOf } from '@/modules/mods/read'
import {
  distinct, NO_ITEMS, typeOfKind,
  type ModAlbum, type ModArtist, type ModArtistPage, type ModCollectionKind, type ModItems, type ModListType, type ModPage,
  type ModPlaylist, type ModSection, type ModTarget,
} from '@/modules/mods/source/collections'
import { linkOwners, plainUrl, urlInText } from '@/modules/mods/source/links'
import { offers } from '@/modules/mods/source/offers'
import type { InstalledMod, ModListKind } from '@/modules/mods/types'
import type { TrackInfo } from '@/types/track'
import { useModsStore } from './index'
import {
  fillAlbum, fillPlaylist, listed, readArtistPage, readItems, readPage, readSections, readSuggestions, readTarget, saysMore,
} from './listings'
import { readModSong } from './songs'

/** 界面上的错误只认得这一句，会换成“模组没有在运行” */
const NOT_RUNNING = 'mod is not running'
/** 点了复制链接的人在等，问不到就算了 */
const LINK_MS = 5_000

export function sourceMod(modId: string, method: string): InstalledMod {
  const mod = useModsStore().find(modId)
  if (!mod?.running) throw new ModFailure(NOT_RUNNING)
  if (!offers(mod, method)) throw new ModFailure(`the source does not support ${method}`)
  return mod
}

/** 有人正看着这一页，脚本可以弹出窗口说明情况 */
async function ask<T>(
  modId: string, method: string, input: unknown, read: (mod: InstalledMod, answer: unknown) => T, timeoutMs?: number,
): Promise<T> {
  sourceMod(modId, method)
  const answer = await callMod(modId, `source.${method}`, input, { waiting: true, ...(timeoutMs ? { timeoutMs } : {}) })
  // 等回答的工夫模组可能更新了
  return read(sourceMod(modId, method), answer)
}

/** 没有 `kind` 就是搜歌 */
export const searchSource = (modId: string, query: string, page: number, kind: ModListKind | null): Promise<ModPage> =>
  ask(modId, 'search', { query, page, ...(kind ? { kind: kind.id } : {}) },
    (mod, answer) => readPage(mod, kind ? typeOfKind(kind) : 'songs', answer))

/** `text` 为空时是热搜 */
export const suggestWords = (modId: string, text: string): Promise<string[]> =>
  ask(modId, 'suggest', { text }, (_, answer) => readSuggestions(answer))

export const exploreSource = (modId: string, tag: string | null, page: number): Promise<ModPage<ModSection[]>> =>
  ask(modId, 'explore', { ...(tag === null ? {} : { tag }), ...(page > 1 ? { page } : {}) }, readSections)

export const exploreSection = (modId: string, section: string, type: ModListType, page: number): Promise<ModPage> =>
  ask(modId, 'exploreMore', { section, page }, (mod, answer) => readPage(mod, type, answer))

export const accountPlaylists = (modId: string): Promise<ModPlaylist[]> =>
  ask(modId, 'playlists', {}, (mod, answer) => readItems(mod, 'playlists', answer).playlists)

/** 平台账号里收藏的专辑和关注的歌手 */
export function savedTargets(modId: string, kind: 'album' | 'artist', page: number): Promise<ModPage<ModTarget[]>> {
  return ask(modId, kind === 'album' ? 'savedAlbums' : 'savedArtists', { page }, (mod, answer) => {
    const value = distinct(listed(answer).map(item => readTarget(mod, kind, item)).filter((item): item is ModTarget => !!item))
    return { value, hasMore: value.length > 0 && saysMore(answer) }
  })
}

export interface ModSongPage<T> { about: T, songs: TrackInfo[] }

/** 歌单和专辑都可以只给一串歌，也可以给 { items, title, … }，标题和简介就一起换成新的 */
export const playlistSongs = (known: ModPlaylist, page: number): Promise<ModPage<ModSongPage<ModPlaylist>>> =>
  ask(known.modId, 'playlist', { id: known.id, page }, (mod, answer) => {
    const { value, hasMore } = readPage(mod, 'songs', answer)
    return { value: { about: isFields(answer) ? fillPlaylist(mod, known, answer) : known, songs: value.songs }, hasMore }
  })

export const albumSongs = (known: ModAlbum, page: number): Promise<ModPage<ModSongPage<ModAlbum>>> =>
  ask(known.modId, 'album', { id: known.id, page }, (mod, answer) => {
    const { value, hasMore } = readPage(mod, 'songs', answer)
    return { value: { about: isFields(answer) ? fillAlbum(mod, known, answer) : known, songs: value.songs }, hasMore }
  })

export const artistPage = (known: ModArtist): Promise<ModArtistPage> =>
  ask(known.modId, 'artist', { id: known.id }, (mod, answer) => readArtistPage(mod, known, answer))

export const artistItems = ({ modId, id }: ModArtist, tab: ModListKind, page: number): Promise<ModPage> =>
  ask(modId, 'artistItems', { id, tab: tab.id, page }, (mod, answer) => readPage(mod, typeOfKind(tab), answer))

type Linkable = Pick<ModTarget, 'modId' | 'id' | 'title'> & { kind: ModCollectionKind | 'song' }
/** 给不出来时是 null，分享照样用名字 */
export async function linkOf({ modId, kind, id, title }: Linkable): Promise<string | null> {
  const answer = await ask(modId, 'link', { target: { type: kind, id, title } }, (_, value) => value, LINK_MS)
  return plainUrl(textOf(isFields(answer) ? answer.url : answer) ?? '')?.href ?? null
}

export type ModLinked = { song: TrackInfo } | { target: ModTarget }
const COLLECTIONS: readonly ModCollectionKind[] = ['playlist', 'album', 'artist']

function readLinked(mod: InstalledMod, answer: unknown): ModLinked | null {
  const found = fieldsOf(answer)
  const song = readModSong(mod, found.song)
  if (song) return { song }
  for (const kind of COLLECTIONS) {
    const target = readTarget(mod, kind, found[kind])
    if (target) return { target }
  }
  return null
}

/** 有模组认的那个网址，没有时是 null */
export function modLinkIn(text: string): string | null {
  const { sources } = useModsStore()
  const url = sources.length ? urlInText(text) : null
  return url && linkOwners(sources, url).length ? url.href : null
}

/** 都说不是自己的就返回 null，一个都没答上来才算失败 */
export async function openLink(address: string): Promise<ModLinked | null> {
  const url = plainUrl(address)
  let failure: unknown = null
  for (const { manifest: { id } } of url ? linkOwners(useModsStore().sources, url) : []) {
    try {
      const linked = await ask(id, 'open', { url: address }, readLinked)
      if (linked) return linked
    } catch (error) {
      failure ??= error
    }
  }
  if (failure) throw failure
  return null
}

export const songsOnly = (songs: TrackInfo[]): ModItems => ({ ...NO_ITEMS, songs })
