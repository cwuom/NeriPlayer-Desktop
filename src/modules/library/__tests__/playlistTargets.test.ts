import { describe, expect, it } from 'vitest'
import { normalizeContinuePlaylists } from '../homeContinue'
import { continuePlaylistTarget } from '../playlistTargets'

const [netease, local] = normalizeContinuePlaylists([
  { id: '11', source: 'netease', name: '最近听的', coverUrl: 'a.jpg', trackCount: 5, lastOpenedAt: 30, openCount: 1 },
  { id: '7', source: 'local', name: '旧名字', trackCount: 1, lastOpenedAt: 20, openCount: 1 },
], [{ id: 7, name: '本地歌单', cover_url: '', track_count: 3 }])

describe('continuePlaylistTarget', () => {
  it('offers favorites and web links only for remote playlists', () => {
    const remote = continuePlaylistTarget(netease)!
    expect(remote.favorite).toMatchObject({ source: 'netease', id: '11' })
    expect(remote.target.webUrl).toContain('music.163.com')
    expect(continuePlaylistTarget(local)).toEqual({
      target: { route: { name: 'local-playlist', params: { id: '7' } } }, favorite: null,
    })
  })

  it('skips playlists that cannot be opened', () => {
    expect(continuePlaylistTarget({ ...local, source: 'unknown' })).toBeNull()
  })
})
