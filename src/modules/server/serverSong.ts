// 服务器歌曲的身份：`subsonic:v1:<配置编号>:<歌曲 ID 的 base64url>`，与 Android ServerSongRef 逐字节一致。
// 编号区分大小写，任何地方都不能转成小写
export const SERVER_SOURCE = 'subsonic'

const TRACK_ID = /^subsonic:v1:([0-9a-f-]{36}):([A-Za-z0-9_-]+)$/

interface TrackIdentity {
  id: string
  source?: string
}

export function isServerTrack(track?: TrackIdentity | null): boolean {
  return !!track && (track.id.startsWith(`${SERVER_SOURCE}:`) || track.source === SERVER_SOURCE)
}

/** 歌曲所属的服务器配置编号，不是合法引用时为 null */
export function serverProfileIdOf(track?: TrackIdentity | null): string | null {
  return TRACK_ID.exec(track?.id ?? '')?.[1] ?? null
}

/** 同步数据里的完整引用 `neri-server://<配置编号>/song/<编码后的歌曲 ID>` */
export function serverMediaUriOf(track?: TrackIdentity | null): string | null {
  const match = TRACK_ID.exec(track?.id ?? '')
  return match && `neri-server://${match[1]}/song/${match[2]}`
}
