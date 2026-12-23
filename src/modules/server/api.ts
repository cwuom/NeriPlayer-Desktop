// 音乐服务器命令的封装。凭据只在后端，这里收发的数据都不含密码和签名地址
import { invoke } from '@tauri-apps/api/core'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { ServerBrowseRequest, ServerPage, ServerProfile } from './types'

export function listServers(): Promise<ServerProfile[]> {
  return invoke<ServerProfile[]>('list_subsonic_servers')
}

export interface NewServer {
  label: string
  address: string
  username: string
  password: string
}

/** 登录验证通过才会保存 */
export function addServer(server: NewServer): Promise<ServerProfile> {
  return invoke<ServerProfile>('add_subsonic_server', { ...server })
}

/** 地址和用户名属于歌曲身份，不能改；密码留空沿用原来的 */
export function updateServer(profile: ServerProfile, label: string, password: string): Promise<ServerProfile> {
  return invoke<ServerProfile>('update_subsonic_server', {
    id: profile.id, label, password, expectedRevision: profile.revision,
  })
}

export function removeServer(id: string): Promise<void> {
  return invoke('remove_subsonic_server', { id })
}

export async function browseServer(profileId: string, request: ServerBrowseRequest): Promise<ServerPage> {
  const page = await invoke<Omit<ServerPage, 'songs'> & { songs: unknown[] }>(
    'browse_subsonic_server', { profileId, request },
  )
  return { ...page, songs: page.songs.map(normalizeTrack) }
}

/** 收听够久之后计入服务器的最近播放与常听排行，startedAtMs 是开始播放的时刻 */
export function scrobbleServerSong(trackId: string, startedAtMs: number): Promise<void> {
  return invoke('scrobble_subsonic_song', { trackId, startedAtMs, submission: true })
}
