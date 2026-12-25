// 把脚本返回的内容认成歌曲、专辑、歌手和歌单。
// 长度和数量都有上限；图片地址要在联网名单里；认不出来的那一项跳过，不影响其他的
import { ModFailure } from '@/modules/mods/failure'
import { modPicture } from '@/modules/mods/network'
import { clippedText, fieldsOf, isFields, listOf, numberOf, textOf, type Fields } from '@/modules/mods/read'
import {
  countItems, distinct, listTypeOf, NO_ITEMS,
  type ModAlbum, type ModArtist, type ModArtistPage, type ModCollectionKind, type ModItems, type ModListType, type ModPage,
  type ModPlaylist, type ModSection, type ModTarget,
} from '@/modules/mods/source/collections'
import { offers } from '@/modules/mods/source/offers'
import type { InstalledMod, ModListKind } from '@/modules/mods/types'
import { artistLinksOf, artistTextOf, badgesOf, readModSong } from './songs'

const MAX_ITEMS = 1_000
const MAX_SECTIONS = 20
const MAX_SUGGESTIONS = 20
const MAX_TEXT = 512
const MAX_PARAGRAPH = 5_000
const MAX_DATE = 40
const MAX_GROUP = 60
const MAX_FACT = 64
const MAX_FACTS = 6
const MAX_TABS = 8
const MAX_COUNT = 1e15
const DEFAULT_TABS: ModListKind[] = [{ id: 'songs', title: null, type: null }, { id: 'albums', title: null, type: null }]

const line = (fields: Fields, name: string): string => clippedText(fields[name], MAX_TEXT)
const paragraph = (fields: Fields, name: string): string => clippedText(fields[name], MAX_PARAGRAPH).trim()
const flag = (value: unknown): boolean | null => (typeof value === 'boolean' ? value : null)
const picture = (mod: InstalledMod, fields: Fields): string => modPicture(mod, fields.coverUrl)

function amount(value: unknown): number | null {
  const count = numberOf(value)
  return count !== null && count >= 0 && count <= MAX_COUNT ? Math.trunc(count) : null
}

function idOf(fields: Fields): string | null {
  const id = textOf(fields.id)
  return id && new TextEncoder().encode(id).length <= 6 * 1024 ? id : null
}

/** 可以直接返回数组，也可以返回 { items } */
export function listed(answer: unknown): unknown[] {
  if (answer == null) return []
  if (Array.isArray(answer)) return answer.slice(0, MAX_ITEMS)
  if (!isFields(answer)) throw new ModFailure('expected a list')
  return listOf(answer.items).slice(0, MAX_ITEMS)
}

export const saysMore = (answer: unknown): boolean => fieldsOf(answer).hasMore === true

const nameOf = (value: unknown): string => clippedText(isFields(value) ? value.name : value, MAX_TEXT)

/** 空着的不算写了 */
const written = (text: string, known: string): string => (text.trim() ? text : known)

/** 歌单内容里也可以带上歌单自己的介绍，写了的才换掉 */
export function fillPlaylist(mod: InstalledMod, known: ModPlaylist, fields: Fields): ModPlaylist {
  return {
    ...known,
    title: written(line(fields, 'title'), known.title),
    description: paragraph(fields, 'description') || known.description,
    coverUrl: picture(mod, fields) || known.coverUrl,
    songCount: amount(fields.songCount) ?? known.songCount,
    editable: flag(fields.editable) ?? known.editable,
    creator: written(nameOf(fields.creator), known.creator),
    playCount: amount(fields.playCount) ?? known.playCount,
    saved: flag(fields.saved) ?? known.saved,
    group: clippedText(fields.group, MAX_GROUP).trim() || known.group,
  }
}

export function newPlaylist(modId: string, id: string, title: string): ModPlaylist {
  return {
    modId, id, title, description: '', coverUrl: '', songCount: null, editable: true, creator: '', playCount: null, saved: null, group: '',
  }
}

export function readPlaylist(mod: InstalledMod, value: unknown): ModPlaylist | null {
  const fields = fieldsOf(value)
  const id = idOf(fields)
  return id && line(fields, 'title').trim() ? fillPlaylist(mod, newPlaylist(mod.manifest.id, id, ''), fields) : null
}

const newAlbum = (modId: string, id: string): ModAlbum => ({
  modId, id, title: '', artist: '', artists: [], coverUrl: '', description: '', songCount: null, date: '', badges: [],
})

export function fillAlbum(mod: InstalledMod, known: ModAlbum, fields: Fields): ModAlbum {
  const [artists, badges] = [artistLinksOf(fields), badgesOf(fields)]
  return {
    ...known,
    title: written(line(fields, 'title'), known.title),
    artist: artistTextOf(fields) || known.artist,
    artists: artists.length ? artists : known.artists,
    coverUrl: picture(mod, fields) || known.coverUrl,
    description: paragraph(fields, 'description') || known.description,
    songCount: amount(fields.songCount) ?? known.songCount,
    date: clippedText(fields.date, MAX_DATE).trim() || known.date,
    badges: badges.length ? badges : known.badges,
  }
}

export function readAlbum(mod: InstalledMod, value: unknown): ModAlbum | null {
  const fields = fieldsOf(value)
  const id = idOf(fields)
  return id && line(fields, 'title').trim() ? fillAlbum(mod, newAlbum(mod.manifest.id, id), fields) : null
}

export function readArtist(mod: InstalledMod, value: unknown): ModArtist | null {
  const fields = fieldsOf(value)
  const id = idOf(fields)
  const name = line(fields, 'name')
  return id && name.trim() ? { modId: mod.manifest.id, id, name, coverUrl: picture(mod, fields), detail: line(fields, 'detail') } : null
}

function tab(value: unknown): ModListKind | null {
  if (!isFields(value)) {
    const type = listTypeOf(value)
    return type && { id: type, title: null, type }
  }
  const id = idOf(value)
  return id ? { id, title: line(value, 'title').trim() || null, type: listTypeOf(value.type) ?? listTypeOf(id) ?? 'songs' } : null
}

function tabsOf(mod: InstalledMod, value: unknown): ModListKind[] {
  if (!offers(mod, 'artistItems')) return []
  if (!Array.isArray(value)) return DEFAULT_TABS
  return distinct(value.map(tab).filter((item): item is ModListKind => !!item)).slice(0, MAX_TABS)
}

/** 脚本只写了一部分时，名字和图片用打开这一页之前就知道的 */
export function readArtistPage(mod: InstalledMod, known: ModArtist, answer: unknown): ModArtistPage {
  if (!isFields(answer)) throw new ModFailure('artist must return an object')
  return {
    artist: {
      ...known,
      name: written(line(answer, 'name'), known.name),
      coverUrl: picture(mod, answer) || known.coverUrl,
      detail: written(line(answer, 'detail'), known.detail),
    },
    backdropUrl: modPicture(mod, answer.backdropUrl),
    description: paragraph(answer, 'description'),
    facts: listOf(answer.facts).map(fact => clippedText(fact, MAX_FACT).trim()).filter(Boolean).slice(0, MAX_FACTS),
    followed: flag(answer.followed),
    tabs: tabsOf(mod, answer.tabs),
  }
}

type Reader = (mod: InstalledMod, value: unknown) => { id: string } | null
const READERS: Record<ModListType, Reader> = {
  songs: readModSong, albums: readAlbum, artists: readArtist, playlists: readPlaylist,
}

export function readItems(mod: InstalledMod, type: ModListType, answer: unknown): ModItems {
  const rows = listed(answer).map(value => READERS[type](mod, value)).filter(row => !!row)
  return { ...NO_ITEMS, [type]: distinct(rows) }
}

/** 空的一页后面不会再有了，不然滚到底会一直问下去 */
export function readPage(mod: InstalledMod, type: ModListType, answer: unknown): ModPage {
  const value = readItems(mod, type, answer)
  return { value, hasMore: countItems(value) > 0 && saysMore(answer) }
}

/** 没写种类的一直都是歌单，早先的模组这样写 */
function readSection(mod: InstalledMod, fields: Fields): ModSection {
  const title = line(fields, 'title')
  const type = listTypeOf(fields.type) ?? 'playlists'
  const id = idOf(fields)
  return {
    id: id ?? `${type}:${title}`, title, type, items: readItems(mod, type, fields),
    // 没有编号就没法告诉脚本要看的是哪一个
    more: id !== null && fields.more === true && offers(mod, 'exploreMore'),
  }
}

/** 编号重复的后面补上序号，两个都留着 */
export function readSections(mod: InstalledMod, answer: unknown): ModPage<ModSection[]> {
  const used = new Map<string, number>()
  const value = listed(answer).filter(isFields).slice(0, MAX_SECTIONS).map(fields => readSection(mod, fields))
    .filter(section => countItems(section.items) > 0)
    .map((section) => {
      const count = (used.get(section.id) ?? 0) + 1
      used.set(section.id, count)
      return count === 1 ? section : { ...section, id: `${section.id}#${count}`, more: false }
    })
  return { value, hasMore: value.length > 0 && saysMore(answer) }
}

/** 搜索建议，可以是文字，也可以是 { text } */
export function readSuggestions(answer: unknown): string[] {
  const words = listed(answer).map(item => clippedText(isFields(item) ? item.text : item, MAX_FACT).trim()).filter(Boolean)
  return [...new Set(words)].slice(0, MAX_SUGGESTIONS)
}

const namesOf = (value: unknown): string =>
  (Array.isArray(value) ? value.map(nameOf).filter(name => name.trim()).join(' / ') : nameOf(value)).slice(0, MAX_TEXT)

const SUBTITLES: Record<ModCollectionKind, (fields: Fields) => string> = {
  playlist: fields => namesOf(fields.creator) || line(fields, 'description'),
  album: fields => namesOf(fields.artists) || namesOf(fields.artist),
  artist: fields => line(fields, 'detail'),
}

/** 模组交来的一个歌单、一张专辑或者一位歌手。歌手的名字写在 name 里 */
export function readTarget(mod: InstalledMod, kind: ModCollectionKind, value: unknown): ModTarget | null {
  const fields = fieldsOf(value)
  const id = textOf(fields.id)
  const title = line(fields, 'title').trim() ? line(fields, 'title') : line(fields, 'name')
  if (!id || id.length > MAX_TEXT || !title.trim()) return null
  return {
    modId: mod.manifest.id, kind, id, title, subtitle: SUBTITLES[kind](fields), coverUrl: picture(mod, fields),
    songCount: amount(fields.songCount),
  }
}

/** 单独打开的一页。`section` 是探索页里点了“更多”的分区 */
export type ModOpened =
  | { kind: 'playlist', value: ModPlaylist }
  | { kind: 'album', value: ModAlbum }
  | { kind: 'artist', value: ModArtist }
  | { kind: 'section', value: Pick<ModSection, 'id' | 'title' | 'type'> }

const OPENED: Record<string, (mod: InstalledMod, id: string, fields: Fields) => ModOpened> = {
  // 什么都没带的地址不知道是不是自己的歌单，先当作只能听
  playlist: (mod, id, fields) => ({
    kind: 'playlist', value: readPlaylist(mod, fields) ?? fillPlaylist(mod, { ...newPlaylist(mod.manifest.id, id, ''), editable: false }, fields),
  }),
  album: (mod, id, fields) => ({ kind: 'album', value: fillAlbum(mod, newAlbum(mod.manifest.id, id), fields) }),
  artist: (mod, id, fields) => ({
    kind: 'artist', value: readArtist(mod, fields) ?? { modId: mod.manifest.id, id, name: '', coverUrl: picture(mod, fields), detail: '' },
  }),
  section: (_, id, fields) => ({ kind: 'section', value: { id, title: line(fields, 'title'), type: listTypeOf(fields.type) ?? 'songs' } }),
}

/** 地址里的编号和打开时带着的内容，标题这些取到以后还会补全 */
export const readOpened = (mod: InstalledMod, kind: string, id: string, state: unknown): ModOpened | null =>
  (Object.prototype.hasOwnProperty.call(OPENED, kind) ? OPENED[kind](mod, id, { ...fieldsOf(state), id }) : null)
