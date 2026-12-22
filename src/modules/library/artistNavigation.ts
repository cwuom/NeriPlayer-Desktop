export interface NeteaseArtistLink {
  id: number
  name: string
}

/** 歌曲对象里带 id 的歌手；和 Android 一样，ar 里没有有效歌手时再看 artists */
export function neteaseArtistsOfSong(song: unknown): NeteaseArtistLink[] {
  if (!song || typeof song !== 'object') return []
  const { ar, artists } = song as { ar?: unknown; artists?: unknown }
  const primary = parseArtists(ar)
  return primary.length ? primary : parseArtists(artists)
}

function parseArtists(value: unknown): NeteaseArtistLink[] {
  if (!Array.isArray(value)) return []
  return value.flatMap((artist: { id?: unknown; name?: unknown } | null) => {
    const id = Number(artist?.id)
    const name = typeof artist?.name === 'string' ? artist.name.trim() : ''
    return Number.isSafeInteger(id) && id > 0 && name ? [{ id, name }] : []
  })
}

export function neteaseSongArtists(detail: unknown, songId: number): NeteaseArtistLink[] {
  if (!detail || typeof detail !== 'object') return []
  const songs = (detail as { songs?: unknown }).songs
  if (!Array.isArray(songs)) return []
  const artists = neteaseArtistsOfSong(songs.find(value => value && typeof value === 'object' && Number(value.id) === songId))
  return artists.filter((artist, index) => artists.findIndex(item => item.id === artist.id) === index)
}
