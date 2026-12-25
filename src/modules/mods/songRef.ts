// 模组歌曲的身份：`mod:v1:<模组编号>:<歌曲编号的 base64url>`，与 Android ModSongRef 逐字节一致
export const MOD_SOURCE = 'mod'

const TRACK_ID = /^mod:v1:([a-z0-9][a-z0-9._-]*\.[a-z0-9._-]+):([A-Za-z0-9_-]+)$/
const MAX_ID_BYTES = 6 * 1024

export interface ModSongRef { modId: string, songId: string }
interface TrackIdentity { id: string, source?: string }

export function isModTrack(track?: TrackIdentity | null): boolean {
  return !!track && track.id.startsWith('mod:v1:')
}

const encode = (raw: string): string => {
  let binary = ''
  for (const byte of new TextEncoder().encode(raw)) binary += String.fromCharCode(byte)
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

function decode(encoded: string): string | null {
  try {
    const binary = atob(encoded.replace(/-/g, '+').replace(/_/g, '/'))
    const bytes = Uint8Array.from(binary, char => char.charCodeAt(0))
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes)
  } catch {
    return null
  }
}

export function modSongRefOf(track?: TrackIdentity | null): ModSongRef | null {
  const match = TRACK_ID.exec(track?.id ?? '')
  const songId = match && decode(match[2])
  return match && songId ? { modId: match[1], songId } : null
}

/** 编号太长或者空着时是 null */
export function modTrackId(modId: string, songId: string): string | null {
  if (!songId || new TextEncoder().encode(songId).length > MAX_ID_BYTES) return null
  const id = `mod:v1:${modId}:${encode(songId)}`
  return TRACK_ID.test(id) ? id : null
}

/** 同步数据里的完整引用 `neri-mod://<模组编号>/song/<编码后的歌曲编号>` */
export function modMediaUriOf(track?: TrackIdentity | null): string | null {
  const match = TRACK_ID.exec(track?.id ?? '')
  return match && `neri-mod://${match[1]}/song/${match[2]}`
}
