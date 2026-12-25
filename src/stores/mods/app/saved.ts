// 媒体库里收藏的歌单、专辑和歌手。只改这台设备上的收藏，用户随时能自己改回来，所以不再问一遍
import { invoke } from '@tauri-apps/api/core'
import { parseBiliPlaylistReference } from '@/modules/library/biliPlaylistReference'
import { parseFavoritePlaylists, type FavoritePlaylist } from '@/modules/library/favoriteArtists'
import { setPlaylistFavorite, type PlaylistFavoriteSource, type PlaylistFavoriteTarget } from '@/modules/library/playlistFavorite'
import { biliNumber } from '@/modules/mods/app/collections'
import { needPlatformId, needText, needTitle, oneOf } from '@/modules/mods/app/input'
import { ModFailure } from '@/modules/mods/failure'
import type { ModAsk, ModInput, ModOperations } from '@/modules/mods/host'
import { fieldsOf, listOf, numberOf, textOf } from '@/modules/mods/read'
import type { InstalledMod } from '@/modules/mods/types'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { TrackInfo } from '@/types/track'
import { modAllows } from '../index'
import { publicCover, shareSongs, usableCover } from '../songs'
import { askingMod } from './context'
import { describeShelfItem, songsOfCollection } from './platform'
import { COLLECTION_KINDS, type CollectionKind } from './platforms/account'
import { savedSeason } from './platforms/bilibili'
import { browseIdOf } from './platforms/youtube'

const MAX_TITLE = 200

/** 应用存收藏时用的来源名 */
const SOURCES: Record<string, Partial<Record<CollectionKind, string>>> = {
  netease: { playlist: 'netease', album: 'neteaseAlbum', artist: 'neteaseArtist' },
  bilibili: { playlist: 'bili', artist: 'biliArtist' },
  youtube: { playlist: 'youtubeMusic', artist: 'youtubeMusicArtist' },
}

interface CollectionKey { platform: string, kind: CollectionKind, id: string }
interface Saved extends CollectionKey { favorite: FavoritePlaylist, tracks: unknown[] }

/** 应用把 YouTube 的专辑也当歌单收藏 */
function keyOf(input: ModInput): CollectionKey {
  const platform = needText(input, 'platform')
  const kind = oneOf(needText(input, 'kind'), COLLECTION_KINDS, 'kind')
  return { platform, kind: platform === 'youtube' && kind === 'album' ? 'playlist' : kind, id: needPlatformId(input) }
}

/** 模组认得的编号，和平台那边列出来的一致 */
function publicId(platform: string, kind: CollectionKind, { id, browseId, playlistId }: FavoritePlaylist): string {
  if (platform !== 'youtube') return biliNumber(parseBiliPlaylistReference(browseId)?.kind, id)
  return (kind === 'artist' ? browseId : playlistId || browseId.replace(/^VL/, '')) || id
}

function asSaved(value: unknown): Saved[] {
  const [favorite] = parseFavoritePlaylists([value])
  if (!favorite) return []
  for (const [platform, kinds] of Object.entries(SOURCES)) {
    const kind = COLLECTION_KINDS.find(item => kinds[item] === favorite.source)
    if (kind) return [{ platform, kind, id: publicId(platform, kind, favorite), favorite, tracks: listOf(fieldsOf(value).tracks) }]
  }
  return []
}

const readSaved = async (): Promise<Saved[]> => (await invoke<unknown[]>('list_favorite_playlists')).flatMap(asSaved)
  .sort((left, right) => right.favorite.sortOrder - left.favorite.sortOrder)

async function find({ platform, kind, id }: CollectionKey): Promise<Saved | undefined> {
  return (await readSaved()).find(item => item.platform === platform && item.kind === kind && item.id === id)
}

async function listSaved(input: ModInput) {
  const wanted = textOf(input.kind)
  const kind = wanted === null ? null : oneOf(wanted, COLLECTION_KINDS, 'kind')
  return (await readSaved()).filter(item => kind === null || item.kind === kind).map(({ platform, kind: own, id, favorite }) => ({
    ...describeShelfItem(platform, own, {
      id, title: favorite.name, creator: favorite.subtitle, songCount: favorite.trackCount, coverUrl: favorite.coverUrl,
    }),
    savedAt: favorite.addedTime,
  }))
}

async function savedSongs(input: ModInput) {
  const key = keyOf(input)
  const saved = await find(key)
  if (!saved) throw new ModFailure(`${key.id} is not saved in the app`)
  return shareSongs(saved.tracks.map(normalizeTrack))
}

type Facts = Pick<PlaylistFavoriteTarget, 'name' | 'coverUrl' | 'trackCount' | 'subtitle'>

/** 收藏一个歌单时，应用重新打开它要用的标识 */
async function targetOf({ platform, id }: CollectionKey, source: PlaylistFavoriteSource, facts: Facts): Promise<PlaylistFavoriteTarget> {
  if (platform === 'youtube') return { ...facts, source, browseId: browseIdOf(id), playlistId: id.replace(/^VL/, '') }
  if (platform !== 'bilibili' || !id.includes(':')) return { ...facts, source, id }
  const { id: number, kind, mid, fid } = await savedSeason(id)
  return { ...facts, source, id: number, biliKind: kind, mid, fid }
}

const setArtist = ({ platform, id }: CollectionKey, source: string, { name, coverUrl, trackCount, subtitle }: Facts, following: boolean) =>
  invoke('set_artist_favorite', {
    artist: { source, id: platform === 'youtube' ? '' : id, name, coverUrl, trackCount, browseId: platform === 'youtube' ? id : null, subtitle }, following,
  })

const WRITE_FAILED = { save: 'it could not be saved', remove: 'it could not be removed' }

const factsOf = (mod: InstalledMod, input: ModInput): Facts => ({
  name: needTitle(input, MAX_TITLE, 'title must not be empty'),
  coverUrl: publicCover(usableCover(mod, input.coverUrl)) ?? '',
  trackCount: Math.max(0, Math.trunc(numberOf(input.songCount) ?? 0)),
  subtitle: (textOf(input.creator) ?? '').trim().slice(0, MAX_TITLE) || undefined,
})

async function save(input: ModInput, ask: ModAsk): Promise<null> {
  const mod = askingMod(ask)
  const key = keyOf(input)
  const facts = factsOf(mod, input)
  const source = SOURCES[key.platform]?.[key.kind]
  if (!source) throw new ModFailure(`the app cannot save ${key.kind}s from ${key.platform}`)
  if (key.kind === 'artist') await setArtist(key, source, facts, true)
  else {
    // 收藏歌单要连歌一起记下来，等于读了一遍平台上的内容
    if (!modAllows(mod, 'platform.read')) throw new ModFailure(`saving ${key.kind}s reads their songs and also needs platform.read`)
    const songs: TrackInfo[] = await songsOfCollection(key.platform, oneOf(needText(input, 'kind'), COLLECTION_KINDS, 'kind'), key.id)
    const target = await targetOf(key, source as PlaylistFavoriteSource, { ...facts, trackCount: facts.trackCount || songs.length })
    await setPlaylistFavorite(target, songs, true)
  }
  if (!await find(key)) throw new ModFailure(WRITE_FAILED.save)
  return null
}

async function unsave(input: ModInput): Promise<null> {
  const key = keyOf(input)
  const saved = await find(key)
  if (!saved) return null
  const { source, id, name, coverUrl, trackCount, subtitle, browseId, playlistId } = saved.favorite
  if (key.kind === 'artist') await setArtist(key, source, { name, coverUrl, trackCount, subtitle }, false)
  else {
    const reference = parseBiliPlaylistReference(browseId)
    await setPlaylistFavorite({
      source: source as PlaylistFavoriteSource, id, name, trackCount, browseId, playlistId, biliKind: reference?.kind, mid: reference?.mid, fid: reference?.fid,
    }, [], false)
  }
  if (await find(key)) throw new ModFailure(WRITE_FAILED.remove)
  return null
}

export const savedOperations: ModOperations = {
  'library.saved': listSaved,
  'library.isSaved': async input => !!await find(keyOf(input)),
  'library.savedSongs': savedSongs,
  'library.save': save,
  'library.unsave': unsave,
}
