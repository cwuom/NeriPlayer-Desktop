// 用户在应用里改模组音源的歌单。怎么改由脚本决定，改完在看着它的页面都会再取一次
import { reactive } from 'vue'
import { defineStore } from 'pinia'
import i18n from '@/i18n'
import { callMod } from '@/modules/mods/api'
import { bestMatch, type MatchCandidate } from '@/modules/mods/app/songMatch'
import { ModFailure } from '@/modules/mods/failure'
import { isFields, textOf } from '@/modules/mods/read'
import type { ModPlaylist } from '@/modules/mods/source/collections'
import { offers, sourceNameOf, isSignedIn } from '@/modules/mods/source/offers'
import type { InstalledMod } from '@/modules/mods/types'
import { useToastStore } from '@/stores/toast'
import { failureText, tellText } from '@/modules/mods/manage/failureText'
import type { TrackInfo } from '@/types/track'
import { accountPlaylists, searchSource, sourceMod } from './catalog'
import { useModsStore } from './index'
import { newPlaylist } from './listings'
import { describeSong, modSourceOf } from './songs'

const WRITE_MS = 60_000
/** 别处来的歌一首首去找，一次找几首 */
const PARALLEL = 3

export interface ModAddition { added: number, missing: TrackInfo[] }

const candidate = ({ title, artist, album, durationMs }: TrackInfo): MatchCandidate => ({ title, artist, album, durationMs })

const write = (modId: string, method: string, input: unknown): Promise<unknown> => {
  sourceMod(modId, method)
  return callMod(modId, `source.${method}`, input, { timeoutMs: WRITE_MS, waiting: true })
}

/** 别处来的歌先在这个音源里找同一首，拿不准的不加，免得歌单里混进别的歌 */
async function sameSong(modId: string, track: TrackInfo): Promise<TrackInfo | null> {
  if (modSourceOf(track) === modId) return track
  if (!offers(useModsStore().find(modId), 'search')) return null
  const best = await bestMatch(candidate(track), async query => (await searchSource(modId, query, 1, null)).value.songs)
  return best?.sure ? best.song : null
}

async function findAll(modId: string, tracks: readonly TrackInfo[]): Promise<(TrackInfo | null)[]> {
  const found: (TrackInfo | null)[] = Array<TrackInfo | null>(tracks.length).fill(null)
  let next = 0
  const work = async (): Promise<void> => {
    while (next < tracks.length) {
      const index = next++
      found[index] = await sameSong(modId, tracks[index])
    }
  }
  await Promise.all(Array.from({ length: Math.min(PARALLEL, tracks.length) }, work))
  return found
}

export const canCreatePlaylist = (mod: InstalledMod): boolean => offers(mod, 'create') && isSignedIn(mod)

export const useModPlaylistsStore = defineStore('modPlaylists', () => {
  const mods = useModsStore()
  const toast = useToastStore()
  const t = i18n.global.t
  /** 每改一次加一，正在看的页面据此重新取 */
  const revisions = reactive<Record<string, number>>({})
  const changed = (modId: string): void => { revisions[modId] = (revisions[modId] ?? 0) + 1 }

  const canEdit = (playlist: ModPlaylist, method: 'rename' | 'delete' | 'remove'): boolean =>
    playlist.editable && offers(mods.find(playlist.modId), method)

  /** 能往里加歌的音源 */
  const targets = (): InstalledMod[] => mods.sources.filter(mod => offers(mod, 'add') && offers(mod, 'playlists') && isSignedIn(mod))
  const open = async (modId: string): Promise<ModPlaylist[]> => (await accountPlaylists(modId)).filter(playlist => playlist.editable)

  /** 做成了是 true。没做成时告诉用户原因 */
  async function attempt(modId: string, work: () => Promise<string>): Promise<boolean> {
    try {
      toast.success(await work())
      return true
    } catch (error) {
      const mod = mods.find(modId)
      toast.error(`${mod ? sourceNameOf(mod) : t('mods.source')}: ${tellText(t, failureText(error, 'mods.browse_failed'))}`)
      return false
    }
  }

  async function make(modId: string, title: string): Promise<ModPlaylist> {
    const answer = await write(modId, 'create', { title })
    const id = textOf(isFields(answer) ? answer.id : answer)
    if (!id) throw new ModFailure('create must return the id')
    changed(modId)
    return newPlaylist(modId, id, title)
  }

  const create = (modId: string, title: string): Promise<boolean> =>
    attempt(modId, async () => t('mods.playlist_created', [(await make(modId, title)).title]))

  async function put(playlist: ModPlaylist, tracks: readonly TrackInfo[]): Promise<string> {
    const found = await findAll(playlist.modId, tracks)
    const songs = [...new Map(found.flatMap(track => (track ? [[track.id, track] as const] : []))).values()]
    if (songs.length) {
      await write(playlist.modId, 'add', { id: playlist.id, songs: songs.map(describeSong) })
      changed(playlist.modId)
    }
    const missing = found.filter(track => !track).length
    if (!missing) return t('mods.playlist_added', [songs.length, playlist.title])
    return songs.length ? t('mods.playlist_added_some', [songs.length, missing]) : t('mods.playlist_not_found')
  }

  const add = (playlist: ModPlaylist, tracks: readonly TrackInfo[]): Promise<boolean> =>
    attempt(playlist.modId, () => put(playlist, tracks))
  const addToNew = (modId: string, title: string, tracks: readonly TrackInfo[]): Promise<boolean> =>
    attempt(modId, async () => put(await make(modId, title), tracks))

  const remove = (playlist: ModPlaylist, tracks: readonly TrackInfo[]): Promise<boolean> => attempt(playlist.modId, async () => {
    await write(playlist.modId, 'remove', { id: playlist.id, songs: tracks.map(describeSong) })
    changed(playlist.modId)
    return t('mods.playlist_removed', [tracks.length])
  })

  const rename = (playlist: ModPlaylist, title: string, description: string): Promise<boolean> => attempt(playlist.modId, async () => {
    await write(playlist.modId, 'rename', { id: playlist.id, title, description })
    changed(playlist.modId)
    return t('mods.playlist_renamed', [title])
  })

  const erase = (playlist: ModPlaylist): Promise<boolean> => attempt(playlist.modId, async () => {
    await write(playlist.modId, 'delete', { id: playlist.id })
    changed(playlist.modId)
    return t('mods.playlist_deleted', [playlist.title])
  })

  return { revisions, canEdit, targets, open, create, add, addToNew, remove, rename, erase }
})
