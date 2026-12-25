// 模组的歌走到应用原有的几处判断时，各自该怎么认
import { describe, expect, it } from 'vitest'
import { modTrackId } from '@/modules/mods/songRef'
import { lxTrackId } from '@/modules/mods/lx/platforms'
import { isBackendCover } from '@/utils/cover/serverCover'
import { trackInfoToLtTrack, toShareableQueueSnapshot } from '@/stores/listenTogether/mapper'
import { artistSearchRoute } from '../artistTrackNavigation'
import { favoriteArtistRoute, favoriteKey, filterFavoriteArtists, isArtistFavoriteSource, parseFavoritePlaylists } from '../favoriteArtists'

const base = { title: '雨停以后', artist: '林间', album: '', durationMs: 1_000, coverUrl: '', audioUrl: '' }
const own = { ...base, id: modTrackId('com.example.a', '1')!, source: 'mod' }

describe('songs of a mod in the rest of the app', () => {
  it('are never shared with an online room', () => {
    expect(trackInfoToLtTrack(own)).toMatchObject({ channelId: 'mod', audioId: own.id.slice(4) })
    const netease = { ...base, id: 'netease:1', source: 'netease' }
    const { queue, resolvedIndex } = toShareableQueueSnapshot([own, netease], 1)
    expect([queue.map(({ channelId }) => channelId), resolvedIndex]).toEqual([['netease'], 0])
    expect(toShareableQueueSnapshot([own, netease], 0).resolvedIndex).toBe(-1)
  })

  it('look for their artist in the same source', () => {
    expect(artistSearchRoute(own)).toEqual({ name: 'explore', query: { q: '林间', platform: 'mod:com.example.a', kind: 'artists' } })
    const lx = { ...own, id: lxTrackId({ platform: 'kg', id: { songmid: 'k1' } })! }
    expect(artistSearchRoute(lx)).toMatchObject({ query: { platform: 'mod:neri.lx/kg' } })
  })

  it('load their covers through the backend', () => {
    expect(['https://a.example/1.jpg#neri-mod=com.example.a', 'https://a.example/1.jpg', '', null].map(isBackendCover)).toEqual([true, false, false, false])
  })

  it('have their artists on a shelf of their own', () => {
    const favorites = parseFavoritePlaylists([
      { id: '-9223372036854775808', name: '林间', source: 'mod-artist:com.example.a', browseId: 'x', addedTime: 2 },
      { id: '5', name: '别人', source: 'neteaseArtist', addedTime: 1 },
      { id: '6', name: '歌单', source: 'mod-playlist:com.example.a', browseId: 'p' },
    ])
    expect(favorites.map(({ source }) => isArtistFavoriteSource(source))).toEqual([true, true, false])
    expect([filterFavoriteArtists(favorites, 'mod'), filterFavoriteArtists(favorites, 'neteaseArtist')].map(list => list.map(({ name }) => name)))
      .toEqual([['林间'], ['别人']])
    expect([favoriteKey(favorites[0]), favoriteKey(favorites[1])]).toEqual(['mod-artist:com.example.a:x', 'neteaseArtist:5'])
    expect(favoriteArtistRoute(favorites[0])).toBeNull()
  })
})
