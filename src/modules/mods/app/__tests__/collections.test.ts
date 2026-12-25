import { describe, expect, it } from 'vitest'
import type { FavoritePlaylist } from '@/modules/library/favoriteArtists'
import { collectionOf, localArtist, localPlaylist, modCollection, savedCollection, serverArtist, serverCollection, youtubeCollection } from '../collections'

const saved = (over: Partial<FavoritePlaylist>): FavoritePlaylist => ({
  id: '1', name: '收藏', coverUrl: '', trackCount: 3, source: 'netease', songs: [], addedTime: 0, modifiedAt: 0, isDeleted: false, sortOrder: 0,
  browseId: '', playlistId: '', subtitle: '某人', ...over,
})
const short = (given: ReturnType<typeof savedCollection>) => given && `${given.platform} ${given.kind} ${given.id}`

describe('lists, albums and artists as a mod sees them', () => {
  it('uses the same ids as the accounts of the platforms', () => {
    expect(short(savedCollection(saved({})))).toBe('netease playlist 1')
    expect(short(savedCollection(saved({ source: 'neteaseAlbum' })))).toBe('netease album 1')
    expect(short(savedCollection(saved({ source: 'biliArtist' })))).toBe('bilibili artist 1')
    expect(short(savedCollection(saved({ source: 'youtubeMusic', id: '-5', browseId: 'VLPL1', playlistId: '' })))).toBe('youtube playlist PL1')
    expect(short(savedCollection(saved({ source: 'youtubeMusicArtist', id: '-5', browseId: 'UC1' })))).toBe('youtube artist UC1')
    expect(savedCollection(saved({}))).toMatchObject({ title: '收藏', creator: '某人', songCount: 3 })
  })

  it('knows a YouTube album by its id', () => {
    const about = { title: '辑' }
    expect(short(youtubeCollection('MPREb_1', undefined, about))).toBe('youtube album MPREb_1')
    expect(short(youtubeCollection('VLOLAK5uy_1', undefined, about))).toBe('youtube album OLAK5uy_1')
    expect(short(youtubeCollection('VLPL1', 'PL1', about))).toBe('youtube playlist PL1')
  })

  it('hands the lists of a mod back with the name of the mod', () => {
    expect(savedCollection(saved({ source: 'mod-album:com.example.a', browseId: 'x1' }))).toMatchObject({ platform: 'com.example.a', kind: 'album', id: 'x1' })
    expect(modCollection({ modId: 'com.example.a', kind: 'artist', id: '2', title: '谁', subtitle: '', coverUrl: '', songCount: null }))
      .toMatchObject({ platform: 'com.example.a', kind: 'artist', songCount: undefined })
  })

  it('says nothing about lists without an id, and nothing about where private ones are', () => {
    expect(savedCollection(saved({ source: 'something' }))).toBeNull()
    expect(savedCollection(saved({ source: 'youtubeMusic' }))).toBeNull()
    expect(collectionOf({ source: 'netease', name: 'x', trackCount: 0 })).toBeNull()
    expect(collectionOf(null)).toBeNull()
    const album = serverCollection({ profileId: 'home', id: 'al-1', name: '辑', artist: '谁', coverUrl: 'http://u:p@home', songCount: 2, playlist: false })
    const artist = serverArtist({ profileId: 'home', id: 'al-1', name: '谁', coverUrl: null, albumCount: 1 })
    expect(JSON.stringify([album, artist, localArtist('谁', 2)])).not.toMatch(/home|al-1/)
    expect(album.id).not.toBe(artist.id)
    expect(localPlaylist({ id: 5, track_count: 2, cover_url: null }, '路上')).toEqual({ platform: 'local', kind: 'playlist', id: '5', title: '路上', coverUrl: null, songCount: 2 })
    expect(localArtist('谁', 2)).toMatchObject({ platform: 'local', kind: 'artist', title: '谁', songCount: 2 })
  })
})
