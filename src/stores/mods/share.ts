// 分享歌曲时的文字：歌名、歌手和网址，模组可以改写。模组音源的歌由它自己给网址
import { trackWebUrl } from '@/modules/links/trackWebUrl'
import { modSongRefOf } from '@/modules/mods/songRef'
import type { TrackInfo } from '@/types/track'
import { modShareText } from './app/lists'
import { linkOf } from './catalog'
import { modSourceOf } from './songs'

async function urlOf(track: TrackInfo): Promise<string | null> {
  const song = modSongRefOf(track)
  if (!song) return trackWebUrl(track) || null
  return linkOf({ modId: song.modId, kind: 'song', id: song.songId, title: track.title }).catch(() => null)
}

export async function trackShareText(track: TrackInfo): Promise<string> {
  const name = `${track.title} - ${track.artist}`
  if (modSourceOf(track) === 'local') return name
  const url = await urlOf(track)
  return modShareText(track, url ? `${name}\n${url}` : name, url)
}
