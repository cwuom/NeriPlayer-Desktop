// 洛雪支持的平台里，应用能搜到歌的那几个。用的是脚本里的缩写。
// 酷我（kw）和咪咕（mg）没有可用的搜索，既找不到歌，也对不上编号
import type { TrackInfo } from '@/types/track'
import { fieldsOf, textOf } from '../read'
import { modSongRefOf, modTrackId } from '../songRef'

export const LX_HOST = 'neri.lx'
export type LxPlatform = 'tx' | 'kg' | 'wy'
export const LX_PLATFORMS: readonly LxPlatform[] = ['tx', 'kg', 'wy']

/** 一首歌在某个平台上的编号，字段的含义与洛雪脚本收到的一致 */
export interface LxSongId {
  songmid: string
  albumId?: string
  /** QQ 音乐的数字编号 */
  songId?: string
  /** QQ 音乐的文件编号和专辑编号 */
  mediaMid?: string
  albumMid?: string
  /** 酷狗的文件编号，以及不同音质各自的文件 */
  hash?: string
  hashes?: Record<string, string>
  albumAudioId?: string
}

export interface LxSongRef { platform: LxPlatform, id: LxSongId }

const TEXT_FIELDS = ['songmid', 'albumId', 'songId', 'mediaMid', 'albumMid', 'hash'] as const

/** 字段的先后、哪些省略都和手机端一样，同一首歌在两边才是同一个编号 */
function encodeId(id: LxSongId): string {
  const fields: Record<string, unknown> = {}
  for (const name of TEXT_FIELDS) if (id[name]) fields[name] = id[name]
  if (id.hashes && Object.keys(id.hashes).length) fields.hashes = id.hashes
  if (id.albumAudioId) fields.albumAudioId = id.albumAudioId
  return JSON.stringify(fields)
}

export const lxTrackId = ({ platform, id }: LxSongRef): string | null => modTrackId(LX_HOST, `${platform}:${encodeId(id)}`)

function hashesOf(value: unknown): Record<string, string> {
  const hashes: Record<string, string> = {}
  for (const [quality, hash] of Object.entries(fieldsOf(value))) if (typeof hash === 'string') hashes[quality] = hash
  return hashes
}

export function readLxId(value: unknown): LxSongId | null {
  const fields = fieldsOf(value)
  const songmid = textOf(fields.songmid)
  if (!songmid) return null
  const id: LxSongId = { songmid, hashes: hashesOf(fields.hashes) }
  for (const name of [...TEXT_FIELDS, 'albumAudioId'] as const) {
    const text = textOf(fields[name])
    if (text) id[name] = text
  }
  return id
}

function parse(text: string): unknown {
  try {
    return JSON.parse(text)
  } catch {
    return null
  }
}

/** 从探索页搜到的 QQ 音乐、酷狗歌曲。归洛雪音源所有，不绑定某个脚本，换一个脚本以后歌单里存下的歌照样能放 */
export function lxSongRefOf(track: Pick<TrackInfo, 'id'>): LxSongRef | null {
  const ref = modSongRefOf(track)
  if (ref?.modId !== LX_HOST) return null
  const colon = ref.songId.indexOf(':')
  const platform = LX_PLATFORMS.find(name => name === ref.songId.slice(0, colon))
  const id = platform && readLxId(parse(ref.songId.slice(colon + 1)))
  return id ? { platform: platform as LxPlatform, id } : null
}

const NETEASE = 'netease:'
/** 有的列表里知道专辑编号，不知道时洛雪那边写 0 */
const neteaseAlbumOf = ({ syncPayload }: TrackInfo): string => textOf(syncPayload?.albumId) ?? '0'

/** 歌曲本来所在的平台和编号，可以直接用；其他来源的歌是 null */
export function homeOf(track: TrackInfo): LxSongRef | null {
  if (!track.id.startsWith(NETEASE)) return lxSongRefOf(track)
  const songmid = track.id.slice(NETEASE.length)
  return songmid ? { platform: 'wy', id: { songmid, albumId: neteaseAlbumOf(track) } } : null
}
