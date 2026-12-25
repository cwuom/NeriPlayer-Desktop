// 洛雪交给脚本的歌曲信息用的是旧版平铺结构，字段名、有哪些字段、是数字还是文字都必须一致
import type { LxPlatform, LxSongId } from './platforms'

export interface LxSongText { title: string, artist: string, album: string, coverUrl: string | null, durationMs: number }

/** 平台给的是数字编号时，洛雪交给脚本的也是数字 */
const number = (id: string): string | number =>
  /^(?:0|-?[1-9]\d*)$/.test(id) && Number.isSafeInteger(Number(id)) ? Number(id) : id

const two = (value: number): string => String(value).padStart(2, '0')

export function interval(durationMs: number): string {
  const seconds = Math.max(0, Math.floor(durationMs / 1000))
  return `${two(Math.floor(seconds / 60))}:${two(seconds % 60)}`
}

function file(id: LxSongId, quality: string): Record<string, unknown> {
  const hash = id.hashes?.[quality] ?? id.hash
  return { size: null, ...(hash ? { hash } : {}) }
}

const PLATFORM_FIELDS: Record<LxPlatform, (id: LxSongId) => Record<string, unknown>> = {
  tx: id => ({
    strMediaMid: id.mediaMid ?? id.songmid, albumMid: id.albumMid ?? '', ...(id.songId ? { songId: number(id.songId) } : {}),
  }),
  kg: id => ({ hash: id.hash ?? null, ...(id.albumAudioId ? { albumAudioId: number(id.albumAudioId) } : {}) }),
  wy: () => ({}),
}

export function musicInfo(platform: LxPlatform, song: LxSongText, id: LxSongId, qualities: readonly string[]): Record<string, unknown> {
  const albumId = id.albumId ?? ''
  return {
    name: song.title,
    singer: song.artist.replace(/ \/ |\//g, '、'),
    source: platform,
    songmid: number(id.songmid),
    interval: interval(song.durationMs),
    albumName: song.album || null,
    img: song.coverUrl ?? '',
    typeUrl: {},
    albumId: platform === 'wy' ? number(albumId) : albumId,
    types: qualities.map(type => ({ type, ...file(id, type) })),
    _types: Object.fromEntries(qualities.map(type => [type, file(id, type)])),
    ...PLATFORM_FIELDS[platform](id),
  }
}
