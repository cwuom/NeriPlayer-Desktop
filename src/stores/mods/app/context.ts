// 各组操作共用的：是哪个模组在问、它交来的歌是哪几首、该记进它日志的话
import { invoke } from '@tauri-apps/api/core'
import { reportToMod } from '@/modules/mods/api'
import { needList, MAX_SONGS, UNKNOWN_SONG } from '@/modules/mods/app/input'
import { ModFailure } from '@/modules/mods/failure'
import type { ModAsk, ModInput } from '@/modules/mods/host'
import type { InstalledMod } from '@/modules/mods/types'
import { normalizeTrack } from '@/modules/playback/trackModel'
import { usePlayerStore } from '@/stores/player'
import type { TrackInfo } from '@/types/track'
import { findSongs, wantedKeyOf } from '../songs'
import { useModsStore } from '../index'

export function askingMod({ modId }: Pick<ModAsk, 'modId'>): InstalledMod {
  const mod = useModsStore().find(modId)
  if (!mod) throw new ModFailure('the mod is no longer installed')
  return mod
}

/** 写进这个模组自己的日志，用户在它的详情里能看到它做过什么 */
export function note(modId: string, message: string): void {
  reportToMod(modId, 'i', message).catch(() => {})
}

/** 队列和全部歌单里的歌。只在模组给的歌没认出来时才读 */
export async function everySong(): Promise<TrackInfo[]> {
  const playlists = await invoke<Array<{ id: string }>>('get_home_local_playlists')
  const lists = await Promise.all(playlists.map(({ id }) => invoke<unknown[]>('get_playlist_tracks', { id }).catch((): unknown[] => [])))
  return [...usePlayerStore().queue, ...lists.flat().map(normalizeTrack)]
}

function checked(values: readonly unknown[], limit: number): readonly unknown[] {
  if (values.length > limit) throw new ModFailure(`up to ${limit} songs at once`)
  return values
}

/** 认得出来的那些和它们在歌单里的键，一首都没有时抛出 */
async function recognized(ask: ModAsk, input: ModInput): Promise<{ song: TrackInfo, key: string }[]> {
  const values = checked(needList(input, 'songs'), MAX_SONGS)
  const songs = await findSongs(askingMod(ask), values, everySong)
  const found = songs.flatMap((song, index) => (song ? [{ song, key: wantedKeyOf(values[index], song) }] : []))
  if (!found.length) throw new ModFailure(UNKNOWN_SONG)
  return found
}

export const foundSongs = async (ask: ModAsk, input: ModInput): Promise<TrackInfo[]> =>
  (await recognized(ask, input)).map(({ song }) => song)

/** 要在歌单里找的是哪几首，和 `listedKeyOf` 比 */
export const foundKeys = async (ask: ModAsk, input: ModInput): Promise<Set<string>> =>
  new Set((await recognized(ask, input)).map(({ key }) => key))

/** 结果要和给的一一对应的，有一首认不出来就算失败 */
export async function pickedSongs(ask: ModAsk, input: ModInput, limit: number): Promise<TrackInfo[]> {
  const songs = await findSongs(askingMod(ask), checked(needList(input, 'songs'), limit), everySong)
  if (!songs.length || songs.some(song => !song)) throw new ModFailure(UNKNOWN_SONG)
  return songs as TrackInfo[]
}

export async function pickedSong(ask: ModAsk, value: unknown): Promise<TrackInfo> {
  const [song] = await findSongs(askingMod(ask), [value], everySong)
  if (!song) throw new ModFailure(UNKNOWN_SONG)
  return song
}
