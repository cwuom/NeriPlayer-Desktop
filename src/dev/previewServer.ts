// 浏览器预览里的假音乐服务器：两台服务器，曲库、歌单、搜索和添加账号都能点，用来看界面
import { sampleCover } from './previewCovers'

const ALBUMS = [
  'Ambient Works', '城市夜行', 'Blue Hour', '雨天的 Lo-fi', 'Merry-Go-Round', '春日影', 'Nightcall', 'Golden Hour',
  'Clair de Lune', '起风了', '稻香与夏天', 'Songs from a Very Long Title That Has to Be Truncated Somewhere',
]
const ARTISTS = ['YOASOBI', '周杰伦', 'Debussy', 'Kavinsky', '米津玄師', '久石譲', 'Oasis']

interface PreviewServer { id: string, label: string, baseUrl: string, username: string, enabled: boolean, revision: number }

let servers: PreviewServer[] = [
  { id: 'preview-nas', label: '家里的 NAS', baseUrl: 'https://music.example.com/navidrome/', username: 'neri', enabled: true, revision: 1 },
  { id: 'preview-office', label: 'Office', baseUrl: 'http://192.168.1.20:4533/', username: 'neri', enabled: true, revision: 1 },
]

const empty = () => ({ albums: [] as object[], artists: [] as object[], songs: [] as object[], hasMore: false })
const later = <T>(value: T, delayMs = 260) => new Promise<T>(resolve => setTimeout(() => resolve(value), delayMs))

function album(profileId: string, index: number, playlist = false) {
  return {
    profileId, id: `${playlist ? 'pl' : 'al'}-${index}`, name: ALBUMS[index % ALBUMS.length],
    artist: playlist ? 'neri' : ARTISTS[index % ARTISTS.length],
    coverUrl: index % 6 === 5 ? null : sampleCover(index), songCount: 8 + index % 7, playlist,
  }
}

function artist(profileId: string, index: number) {
  return {
    profileId, id: `ar-${index}`, name: ARTISTS[index % ARTISTS.length] + (index >= ARTISTS.length ? ` ${index}` : ''),
    coverUrl: index % 3 ? sampleCover(index + 3) : null, albumCount: 1 + index % 5,
  }
}

function song(profileId: string, index: number) {
  const audioId = `v1:${profileId}:${btoa(`song-${index}`).replace(/=+$/, '')}`
  return {
    id: `subsonic:${audioId}`, title: `${ALBUMS[(index * 5) % ALBUMS.length]} ${index + 1}`,
    artist: ARTISTS[index % ARTISTS.length], album: ALBUMS[index % ALBUMS.length],
    duration_ms: 150_000 + index % 90 * 1_000, cover_url: sampleCover(index % 12), url: '',
    channelId: 'subsonic', audioId, source: 'subsonic',
  }
}

const rows = <T>(count: number, create: (index: number) => T, start = 0) =>
  Array.from({ length: count }, (_, index) => create(start + index))

function browse(profileId: string, request: Record<string, unknown>) {
  const offset = Number(request.offset ?? 0)
  const size = Number(request.size ?? 0)
  const pageOf = <T>(total: number, create: (index: number) => T) => rows(Math.max(0, Math.min(size, total - offset)), create, offset)
  const matches = (name: string) => name.toLowerCase().includes(String(request.query ?? '').toLowerCase())
  switch (request.kind) {
    case 'albums': return { ...empty(), albums: pageOf(140, index => album(profileId, index)), hasMore: offset + size < 140 }
    case 'songs': return {
      ...empty(), songs: pageOf(1300, index => song(profileId, index)).filter(item => matches(item.title)),
      hasMore: offset + size < 1300, artistArtwork: { 'ar-0': sampleCover(4) },
    }
    case 'searchAlbums': return { ...empty(), albums: rows(12, index => album(profileId, index)).filter(item => matches(item.name)) }
    case 'searchArtists': return { ...empty(), artists: rows(7, index => artist(profileId, index)).filter(item => matches(item.name)) }
    case 'artists': return { ...empty(), artists: rows(23, index => artist(profileId, index)) }
    case 'playlists': return { ...empty(), albums: rows(4, index => album(profileId, index, true)) }
    case 'favorites': return { ...empty(), songs: rows(9, index => song(profileId, index * 3)) }
    case 'random': return { ...empty(), songs: rows(size, index => song(profileId, Math.floor(Math.random() * 40) * 30 + index)) }
    case 'artist': return { ...empty(), artists: [artist(profileId, Number(String(request.id).slice(3)))], albums: rows(5, index => album(profileId, index)) }
    default: {
      const index = Number(String(request.id).slice(3))
      return { ...empty(), albums: [album(profileId, index, request.kind === 'playlist')], songs: rows(8 + index % 7, item => song(profileId, item)) }
    }
  }
}

export function respondServer(cmd: string, args?: Record<string, unknown>): unknown {
  switch (cmd) {
    case 'list_subsonic_servers': return servers
    case 'add_subsonic_server': {
      // 地址里带 fail 时模拟登录失败，用来看错误提示
      if (String(args?.address).includes('fail')) return later(null, 700).then(() => { throw new Error('API error: subsonic:auth') })
      const added = {
        id: `preview-${Date.now()}`, label: String(args?.label || 'Navidrome'), baseUrl: String(args?.address),
        username: String(args?.username), enabled: true, revision: 1,
      }
      servers = [...servers, added]
      return later(added, 700)
    }
    case 'update_subsonic_server': {
      servers = servers.map(server => (server.id === args?.id ? { ...server, label: String(args?.label || server.label), revision: server.revision + 1 } : server))
      return later(servers.find(server => server.id === args?.id), 700)
    }
    case 'remove_subsonic_server':
      servers = servers.filter(server => server.id !== args?.id)
      return null
    case 'browse_subsonic_server':
      return later(browse(String(args?.profileId), (args?.request ?? {}) as Record<string, unknown>))
  }
  return undefined
}
