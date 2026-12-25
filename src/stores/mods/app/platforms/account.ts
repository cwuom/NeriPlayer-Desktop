// 用户登录的内置平台账号，三个平台写成同一个样子。模组拿到的只有歌单和歌曲，登录凭据留在后端
import { ModFailure } from '@/modules/mods/failure'
import type { TrackInfo } from '@/types/track'

export type CollectionKind = 'playlist' | 'album' | 'artist'
export const COLLECTION_KINDS: readonly CollectionKind[] = ['playlist', 'album', 'artist']

/** 只能看的一项：收藏的歌单、专辑、歌手，或者平台推荐的 */
export interface ShelfItem {
  id: string
  title: string
  creator?: string
  songCount?: number | null
  coverUrl?: string | null
}

/** 自己建的歌单。`liked` 是平台自己的「我喜欢的音乐」 */
export interface OwnPlaylist {
  id: string
  title: string
  songCount: number
  liked: boolean
  coverUrl: string | null
}

export interface AccountLyrics { lyric: string | null, translated: string | null, romanized: string | null }

type Read<T> = () => Promise<T>

export interface PlatformAccount {
  id: string
  name: () => string
  signedIn: () => boolean
  playlists: Read<OwnPlaylist[]>
  songs: (id: string) => Promise<TrackInfo[]>
  search: (query: string) => Promise<TrackInfo[]>
  /** 没有的几样是平台没有，或者电脑上还读不了 */
  collections: Partial<Record<string, Read<ShelfItem[]>>>
  tracks: Partial<Record<string, Read<TrackInfo[]>>>
  contents: Partial<Record<CollectionKind, (id: string) => Promise<TrackInfo[]>>>
  song: (id: string) => Promise<TrackInfo | null>
  lyrics?: (id: string) => Promise<AccountLyrics | null>
  /** 返回真正加进去的数量 */
  add?: (id: string, songs: TrackInfo[]) => Promise<number>
  setLiked?: (song: TrackInfo, liked: boolean) => Promise<void>
}

/** `+12` 和 `012` 也读得成数字，但那不是平台给过的编号 */
export function numberId(id: string, what: string): number {
  const value = Number(id)
  if (!/^[1-9]\d*$/.test(id) || !Number.isSafeInteger(value)) throw new ModFailure(`${id} is not ${what}`)
  return value
}

export const firstOf = (songs: readonly TrackInfo[], id: string): TrackInfo | null => songs.find(song => song.id === id) ?? null
