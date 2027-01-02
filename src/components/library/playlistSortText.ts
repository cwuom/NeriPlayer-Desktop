import type { PlaylistSortBy } from '@/composables/library/usePlaylistSort'

export const PLAYLIST_SORT_LABELS: Record<PlaylistSortBy, string> = {
  default: 'library.local_sort_default',
  title: 'library.local_sort_title',
  artist: 'library.local_sort_artist',
  album: 'library.local_sort_album',
  duration: 'library.local_sort_duration',
  added: 'library.playlist_sort_added',
  plays: 'library.playlist_sort_plays',
  listened: 'library.playlist_sort_listened',
  played: 'library.playlist_sort_played',
}

type Directions = readonly [ascending: string, descending: string]
const TEXT: Directions = ['library.playlist_sort_a_to_z', 'library.playlist_sort_z_to_a']
const COUNT: Directions = ['library.playlist_sort_fewest', 'library.playlist_sort_most']

/** 「最多在前」比「降序」好懂，说法跟着排序项变 */
export const PLAYLIST_SORT_DIRECTIONS: Record<PlaylistSortBy, Directions> = {
  default: ['library.playlist_sort_original', 'library.playlist_sort_reversed'],
  title: TEXT,
  artist: TEXT,
  album: TEXT,
  duration: ['library.playlist_sort_shortest', 'library.playlist_sort_longest'],
  added: ['library.playlist_sort_oldest', 'library.playlist_sort_newest'],
  plays: COUNT,
  listened: COUNT,
  played: ['library.playlist_sort_longest_ago', 'library.playlist_sort_most_recent'],
}

/** 歌名、歌手和时长行里本来就有，不再标一遍；专辑只在没有专辑列的页面标 */
export function hasSortDetail(by: PlaylistSortBy, albumShown = false): boolean {
  return by === 'album' ? !albumShown : by === 'added' || by === 'plays' || by === 'listened' || by === 'played'
}
