export interface NeteaseArtistLink {
  id: number
  name: string
}

/** 歌曲对象里带 id 的歌手；和 Android 一样，ar 里没有有效歌手时再看 artists */
export function neteaseArtistsOfSong(song: unknown): NeteaseArtistLink[] {
  return namedArtistsOfSong(song).filter(artist => artist.id > 0)
}

/** 和带 id 的歌手同在一个列表、自己却没有 id 的歌手名：不能跳转，只能按名字屏蔽 */
export function neteaseNameOnlyArtistsOfSong(song: unknown): string[] {
  return namedArtistsOfSong(song).filter(artist => artist.id === 0).map(artist => artist.name)
}

/** 没有有效 id 的歌手 id 记为 0；整个列表都没有 id 时不用它，由展示的歌手名兜底 */
function namedArtistsOfSong(song: unknown): NeteaseArtistLink[] {
  if (!song || typeof song !== 'object') return []
  const { ar, artists } = song as { ar?: unknown; artists?: unknown }
  return [ar, artists].map(parseArtists).find(list => list.some(artist => artist.id > 0)) ?? []
}

function parseArtists(value: unknown): NeteaseArtistLink[] {
  if (!Array.isArray(value)) return []
  return value.flatMap((artist: { id?: unknown; name?: unknown } | null) => {
    const id = Number(artist?.id)
    const name = typeof artist?.name === 'string' ? artist.name.trim() : ''
    return name ? [{ id: Number.isSafeInteger(id) && id > 0 ? id : 0, name }] : []
  })
}

export function neteaseSongOfDetail(detail: unknown, songId: number): unknown {
  if (!detail || typeof detail !== 'object') return undefined
  const songs = (detail as { songs?: unknown }).songs
  if (!Array.isArray(songs)) return undefined
  return songs.find(value => value && typeof value === 'object' && Number(value.id) === songId)
}

export function neteaseSongArtists(detail: unknown, songId: number): NeteaseArtistLink[] {
  const artists = neteaseArtistsOfSong(neteaseSongOfDetail(detail, songId))
  return artists.filter((artist, index) => artists.findIndex(item => item.id === artist.id) === index)
}
