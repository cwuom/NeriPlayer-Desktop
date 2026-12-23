// 自建音乐服务器（Navidrome / OpenSubsonic）的前端模型，与后端 subsonic_cmd 的返回值一一对应
import type { TrackInfo } from '@/types/track'

export interface ServerProfile {
  /** 写进歌曲引用的固定编号，改名和换密码都不变 */
  id: string
  label: string
  /** 恒以 / 结尾 */
  baseUrl: string
  username: string
  enabled: boolean
  revision: number
}

/** 专辑，或服务器上的歌单（playlist 为 true，artist 是歌单的主人） */
export interface ServerAlbum {
  profileId: string
  id: string
  name: string
  artist: string
  coverUrl: string | null
  songCount: number
  playlist: boolean
}

export interface ServerArtist {
  profileId: string
  id: string
  name: string
  coverUrl: string | null
  albumCount: number
}

export interface ServerPage {
  albums: ServerAlbum[]
  artists: ServerArtist[]
  songs: TrackInfo[]
  hasMore: boolean
  /** 歌手 ID 到其歌曲封面，服务器没给歌手图时顶替 */
  artistArtwork?: Record<string, string>
}

export type ServerAlbumOrder = 'name' | 'newest' | 'recent' | 'frequent'

/** 探索页跨服务器搜索的分类 */
export const SERVER_SEARCH_KINDS = ['songs', 'albums', 'artists'] as const
export type ServerSearchKind = typeof SERVER_SEARCH_KINDS[number]

/** 探索页没有关键词时的内容 */
export const SERVER_DISCOVERIES = ['newest', 'recent', 'frequent', 'random'] as const
export type ServerDiscovery = typeof SERVER_DISCOVERIES[number]

export type ServerBrowseRequest =
  | { kind: 'albums', order: ServerAlbumOrder, offset: number, size: number }
  | { kind: 'songs' | 'searchAlbums' | 'searchArtists', query: string, offset: number, size: number }
  | { kind: 'artists' | 'playlists' | 'favorites' }
  | { kind: 'random', size: number }
  | { kind: 'album' | 'playlist' | 'artist', id: string }

export interface ServerAudioDetails {
  mimeType: string | null
  codecLabel: string | null
  bitrateKbps: number | null
  sampleRateHz: number | null
  bitDepth: number | null
  channelCount: number | null
  /** 服务器登记的大小，文件换过而曲库没重扫时会对不上；下载只在响应没有报长度时用它核对 */
  size: number | null
  suffix: string | null
  durationMs: number | null
}

export interface ServerAudioSource {
  /** 不含凭据的占位地址，后端发送时才签名 */
  url: string
  details: ServerAudioDetails
}
