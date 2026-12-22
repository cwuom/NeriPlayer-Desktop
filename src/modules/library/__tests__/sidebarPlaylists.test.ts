import { describe, expect, it } from 'vitest'
import { normalizeContinuePlaylists } from '../homeContinue'
import { buildSidebarPlaylists, keepListedOrder } from '../sidebarPlaylists'

const recent = normalizeContinuePlaylists([
  { id: '11', source: 'netease', name: '最近听的', coverUrl: 'a.jpg', trackCount: 5, lastOpenedAt: 30, openCount: 1 },
  { id: '7', source: 'local', name: '旧名字', trackCount: 1, lastOpenedAt: 20, openCount: 1 },
], [{ id: 7, name: '本地歌单', cover_url: '', track_count: 3 }])

describe('buildSidebarPlaylists', () => {
  it('lists recently opened playlists first, then the ones on each platform', () => {
    const items = buildSidebarPlaylists(recent, {
      netease: [{ id: 11, name: '最近听的' }, { id: 12, name: '另一张' }],
      youtube: [{ id: 'VLabc', name: 'Mix' }],
    })
    expect(items.map(item => item.key)).toEqual(['netease:11', 'local:7', 'netease:12', 'youtubeMusic:VLabc'])
    expect(items[1].target.route).toEqual({ name: 'local-playlist', params: { id: '7' } })
    expect(items[3].target.route).toEqual({ name: 'youtube-playlist', params: { browseId: 'VLabc' } })
  })

  it('offers favorites and web links only for remote playlists', () => {
    const [netease, local] = buildSidebarPlaylists(recent, {})
    expect(netease.favorite).toMatchObject({ source: 'netease', id: '11' })
    expect(netease.target.webUrl).toContain('music.163.com')
    expect(local.favorite).toBeNull()
    expect(local.target.webUrl).toBeUndefined()
  })

  it('drops owned playlists that repeat a name and stops at the limit', () => {
    const owned = { netease: [{ id: 1, name: '本地歌单' }, { id: 2, name: '二' }, { id: 3, name: '三' }] }
    expect(buildSidebarPlaylists(recent, owned, 3).map(item => item.key)).toEqual(['netease:11', 'local:7', 'netease:2'])
  })
})

describe('keepListedOrder', () => {
  const item = (key: string) => ({ key })
  it('keeps listed rows in place and puts new ones on top', () => {
    const next = keepListedOrder(['a', 'b', 'c'], [item('c'), item('new'), item('a')])
    expect(next.map(row => row.key)).toEqual(['new', 'a', 'c'])
  })
  it('uses the given order the first time', () => {
    expect(keepListedOrder([], [item('b'), item('a')]).map(row => row.key)).toEqual(['b', 'a'])
  })
})
