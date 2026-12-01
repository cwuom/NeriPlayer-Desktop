import { describe, expect, it, vi } from 'vitest'
import { platformPlaylistFavoriteTarget } from '../playlistFavorite'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

describe('platformPlaylistFavoriteTarget', () => {
  it('maps NetEase playlists and albums', () => {
    expect(platformPlaylistFavoriteTarget('netease', { id: 12, name: ' 城市夜行 ', coverUrl: 'c', trackCount: 8 })).toEqual({
      source: 'netease', id: '12', name: '城市夜行', coverUrl: 'c', trackCount: 8,
    })
    expect(platformPlaylistFavoriteTarget('netease', { id: '3', name: 'A' }, { album: true })?.source).toBe('neteaseAlbum')
    expect(platformPlaylistFavoriteTarget('netease', { id: 'abc', name: 'A' })).toBeNull()
  })

  it('keeps the Bilibili kind, owner and fid, and needs the owner for collections', () => {
    expect(platformPlaylistFavoriteTarget('bilibili', {
      id: 30, name: 'Season', kind: 'COLLECTION', mid: '88', uploader: 'UP',
    })).toMatchObject({ source: 'bili', id: '30', biliKind: 'COLLECTION', mid: '88', subtitle: 'UP' })
    expect(platformPlaylistFavoriteTarget('bilibili', { id: 30, name: 'Season', kind: 'SERIES' })).toBeNull()
    expect(platformPlaylistFavoriteTarget('bilibili', { id: 1, name: 'Mine', kind: 'CREATED_FAVORITE', fid: '5', mid: '9' }))
      .toMatchObject({ biliKind: 'CREATED_FAVORITE', fid: '5', mid: '9' })
  })

  it('maps YouTube Music playlists but not albums', () => {
    expect(platformPlaylistFavoriteTarget('youtube', { id: 'VLPLdemo', name: 'Mix' })).toMatchObject({
      source: 'youtubeMusic', browseId: 'VLPLdemo', playlistId: 'PLdemo',
    })
    expect(platformPlaylistFavoriteTarget('youtube', { id: 'MPREb_album', name: 'Album' })).toBeNull()
  })

  it('never offers local or unknown sources', () => {
    for (const platform of ['local', 'localArtist', undefined, 'qq']) {
      expect(platformPlaylistFavoriteTarget(platform, { id: 1, name: 'A' })).toBeNull()
    }
    expect(platformPlaylistFavoriteTarget('netease', { id: 1, name: '  ' })).toBeNull()
    expect(platformPlaylistFavoriteTarget('youtube', { id: ' ', name: 'A' })).toBeNull()
    // 旧缓存里可能缺 id
    expect(platformPlaylistFavoriteTarget('youtube', { id: undefined as unknown as string, name: 'A' })).toBeNull()
  })
})
