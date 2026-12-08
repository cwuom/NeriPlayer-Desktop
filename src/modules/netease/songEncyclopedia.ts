// 网易云歌曲百科（对齐 Android SongEncyclopediaContent）：数据由后端汇总，这里只决定展示哪些行
import { invoke } from '@tauri-apps/api/core'

export interface EncyclopediaCreditRole {
  role: string
  names: string[]
}

export interface EncyclopediaArtist {
  artistId: number
  name: string
  picUrl: string | null
  briefDesc: string | null
  albumSize: number | null
  musicSize: number | null
}

/** 与 neri-platform api/netease/encyclopedia.rs 的 SongEncyclopedia 同构 */
export interface SongEncyclopedia {
  songId: number
  musicInfo: { genres: string[]; tags: string[]; language: string | null; bpm: number | null }
  awards: Array<{ title: string; detail: string | null }>
  appearances: string[]
  credits: {
    lyricists: string[]
    composers: string[]
    arrangers: string[]
    producers: string[]
    otherRoles: EncyclopediaCreditRole[]
  } | null
  albumId: number | null
  albumName: string | null
  albumPicUrl: string | null
  albumCompany: string | null
  publishTimeMs: number | null
  artist: EncyclopediaArtist | null
}

/** labelKey 走 i18n；创作角色名是接口原文，放在 label；两者都没有时按「标题 + 说明」两行展示 */
export interface EncyclopediaRow {
  labelKey?: string
  label?: string
  value: string
  detail?: string
}

export type EncyclopediaSectionId = 'detail' | 'artist' | 'basic' | 'music' | 'credits' | 'awards'

export interface EncyclopediaSection {
  id: EncyclopediaSectionId
  titleKey: string
  icon: string
  rows: EncyclopediaRow[]
}

export interface EncyclopediaTrack {
  title: string
  artist: string
  album: string
}

/** 返回 null 表示这首歌没有百科资料（接口可达，只是没有基础板块） */
export function fetchNeteaseSongEncyclopedia(songId: string): Promise<SongEncyclopedia | null> {
  return invoke<SongEncyclopedia | null>('get_netease_song_encyclopedia', { songId: Number(songId) })
}

const VALUE_SEPARATOR = ' / '

function row(labelKey: string, value: string | null | undefined): EncyclopediaRow[] {
  const text = value?.trim()
  return text ? [{ labelKey, value: text }] : []
}

function listRow(labelKey: string, values: readonly string[]): EncyclopediaRow[] {
  return row(labelKey, values.filter(value => value.trim()).join(VALUE_SEPARATOR))
}

/** 发行日期只显示到年月日，用接口给的毫秒时间戳按本地时区换算 */
export function formatEncyclopediaDate(epochMs: number): string {
  const date = new Date(epochMs)
  const pad = (value: number) => String(value).padStart(2, '0')
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
}

function detailRows(data: SongEncyclopedia, fallbackAlbum: string): EncyclopediaRow[] {
  const { genres, language, bpm } = data.musicInfo
  return [
    ...listRow('player.encyclopedia_genres', genres),
    ...row('player.encyclopedia_language', language),
    ...row('player.encyclopedia_bpm', bpm && bpm > 0 ? String(bpm) : null),
    // 专辑优先用接口给的名字，拿不到才用曲目自带的
    ...row('player.track_detail_album', data.albumName || fallbackAlbum),
    ...row('player.encyclopedia_publish_date', data.publishTimeMs ? formatEncyclopediaDate(data.publishTimeMs) : null),
    ...row('player.encyclopedia_company', data.albumCompany),
  ]
}

function creditRows(credits: SongEncyclopedia['credits']): EncyclopediaRow[] {
  if (!credits) return []
  return [
    ...listRow('player.encyclopedia_lyricist', credits.lyricists),
    ...listRow('player.encyclopedia_composer', credits.composers),
    ...listRow('player.encyclopedia_arranger', credits.arrangers),
    ...listRow('player.encyclopedia_producer', credits.producers),
    ...credits.otherRoles.map(role => ({ label: role.role, value: role.names.join(VALUE_SEPARATOR) })),
  ]
}

function awardRows(data: SongEncyclopedia): EncyclopediaRow[] {
  return [
    ...data.awards.map(award => (award.detail ? { value: award.title, detail: award.detail } : { value: award.title })),
    ...data.appearances.flatMap(appearance => row('player.encyclopedia_appearance', appearance)),
  ]
}

/** 按 Android 的模块顺序排出各分区，没有内容的分区整块不显示；只展示接口给出的字段 */
export function buildEncyclopediaSections(data: SongEncyclopedia, track: EncyclopediaTrack): EncyclopediaSection[] {
  const sections: EncyclopediaSection[] = [
    { id: 'detail', titleKey: 'player.encyclopedia_section_detail', icon: 'library_music', rows: detailRows(data, track.album) },
    { id: 'artist', titleKey: 'player.encyclopedia_section_artist', icon: 'person', rows: [] },
    {
      id: 'basic',
      titleKey: 'player.encyclopedia_section_basic',
      icon: 'info',
      rows: [...row('player.track_detail_title', track.title), ...row('player.track_detail_artist', track.artist)],
    },
    { id: 'music', titleKey: 'player.encyclopedia_section_music', icon: 'graphic_eq', rows: listRow('player.encyclopedia_tags', data.musicInfo.tags) },
    { id: 'credits', titleKey: 'player.encyclopedia_section_credits', icon: 'groups', rows: creditRows(data.credits) },
    { id: 'awards', titleKey: 'player.encyclopedia_section_awards', icon: 'emoji_events', rows: awardRows(data) },
  ]
  return sections.filter(section => (section.id === 'artist' ? !!data.artist : section.rows.length > 0))
}

/** 专辑数和单曲数都给了才显示（对齐 Android buildEncyclopediaArtistMeta） */
export function encyclopediaArtistCounts(artist: EncyclopediaArtist): { albums: number; songs: number } | null {
  if (artist.albumSize == null || artist.musicSize == null) return null
  return { albums: artist.albumSize, songs: artist.musicSize }
}
