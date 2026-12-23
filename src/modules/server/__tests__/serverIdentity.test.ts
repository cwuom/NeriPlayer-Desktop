import { describe, expect, it } from 'vitest'
import { artistSearchRoute } from '@/modules/library/artistTrackNavigation'
import type { TrackInfo } from '@/types/track'
import { isTransientServerError, SERVER_ERROR_CODES, serverErrorCode, serverErrorMessageKey } from '../errors'
import { serverAlbumRoute, serverArtistRoute } from '../routes'
import { isServerTrack, serverMediaUriOf, serverProfileIdOf } from '../serverSong'
import en from '@/i18n/en.json'
import ja from '@/i18n/ja.json'
import zhCN from '@/i18n/zh-CN.json'
import zhTW from '@/i18n/zh-TW.json'

const PROFILE = '11111111-1111-4111-8111-111111111111'

describe('server errors', () => {
  it('reads the code from backend messages and falls back for anything else', () => {
    expect(serverErrorCode(new Error('API error: subsonic:auth'))).toBe('auth')
    expect(serverErrorCode('API error: subsonic:config_changed')).toBe('config_changed')
    expect(serverErrorCode('API error: subsonic:rate_limit retry_after_ms=5000')).toBe('rate_limit')
    expect(serverErrorCode('subsonic:made_up')).toBeNull()
    expect(serverErrorCode(null)).toBeNull()
    expect(serverErrorMessageKey(new Error('boom'))).toBe('server.error_unknown')
  })

  it('retries only failures that can pass on their own', () => {
    expect(SERVER_ERROR_CODES.filter(isTransientServerError)).toEqual(['rate_limit', 'service', 'network', 'timeout'])
    expect(isTransientServerError(null)).toBe(false)
  })

  it('has a message for every code in every language', () => {
    for (const messages of [en, ja, zhCN, zhTW]) {
      const server: Record<string, string> = messages.server
      for (const code of [...SERVER_ERROR_CODES, 'unknown']) expect(server[`error_${code}`]).toBeTruthy()
    }
  })
})

describe('server song identity', () => {
  it('extracts the profile without touching the case of the song id', () => {
    const id = `subsonic:v1:${PROFILE}:QWJD`
    expect(serverProfileIdOf({ id })).toBe(PROFILE)
    expect(isServerTrack({ id })).toBe(true)
    expect(isServerTrack({ id: 'local', source: 'subsonic' })).toBe(true)
    expect(isServerTrack({ id: 'netease:1' })).toBe(false)
    expect(serverMediaUriOf({ id })).toBe(`neri-server://${PROFILE}/song/QWJD`)
    expect(serverMediaUriOf({ id: 'netease:1' })).toBeNull()
    expect(serverProfileIdOf({ id: 'subsonic:v2:x:y' })).toBeNull()
    expect(serverProfileIdOf(null)).toBeNull()
  })

  it('looks an artist up by name on the servers because songs carry no artist id', () => {
    const track = { id: `subsonic:v1:${PROFILE}:QWJD`, title: 'T', artist: ' Kavinsky ', album: '', durationMs: 1, coverUrl: '', audioUrl: '' } as TrackInfo
    expect(artistSearchRoute(track)).toEqual({ name: 'explore', query: { q: 'Kavinsky', platform: 'server', kind: 'artists' } })
    expect(artistSearchRoute({ ...track, artist: ' ' })).toBeNull()
  })
})

describe('server routes', () => {
  it('separates albums from playlists and carries what the page shows first', () => {
    const album = { profileId: PROFILE, id: 'a/1', name: 'N', artist: 'A', coverUrl: null, songCount: 2, playlist: false }
    expect(serverAlbumRoute(album)).toEqual({
      name: 'server-album', params: { profileId: PROFILE, id: 'a/1' }, query: { name: 'N', artist: 'A', cover: '' },
    })
    expect(serverAlbumRoute({ ...album, playlist: true })).toMatchObject({ name: 'server-playlist' })
    expect(serverArtistRoute({ profileId: PROFILE, id: 'x', name: 'A', coverUrl: null, albumCount: 1 }, 'song-cover'))
      .toMatchObject({ name: 'server-artist', query: { cover: 'song-cover' } })
  })
})
