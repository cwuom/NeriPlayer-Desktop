import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

const { importM3uPlaylists, isPlaylistFile, playlistFileName, playlistFiles } = await import('../m3uPlaylists')

describe('m3u playlist helpers', () => {
  it('recognises playlist files by extension', () => {
    expect(isPlaylistFile('/music/list.m3u')).toBe(true)
    expect(isPlaylistFile('C:\\Music\\LIST.M3U8')).toBe(true)
    expect(isPlaylistFile('/music/list.m3u8.bak')).toBe(false)
    expect(isPlaylistFile('/music/song.mp3')).toBe(false)
    expect(playlistFiles(['/a.m3u', '/b.flac', '/a.m3u', '/c.m3u8'])).toEqual(['/a.m3u', '/c.m3u8'])
  })

  it('turns playlist names into safe file names', () => {
    expect(playlistFileName('Road Trip')).toBe('Road Trip.m3u8')
    expect(playlistFileName('A/B: "best" <mix>?')).toBe('A B best mix.m3u8')
    expect(playlistFileName('ends with dots...')).toBe('ends with dots.m3u8')
    expect(playlistFileName('  ')).toBe('playlist.m3u8')
  })

  it('imports files one by one and adds up the outcome', async () => {
    const seen: string[] = []
    const summary = await importM3uPlaylists(['/x/one.m3u8', '/x/cover.jpg', '/x/empty.m3u', '/x/broken.m3u'], 'tpl', async (path, template) => {
      seen.push(path)
      expect(template).toBe('tpl')
      if (path.endsWith('broken.m3u')) throw new Error('unreadable')
      if (path.endsWith('empty.m3u')) return { playlistId: null, name: 'empty', added: 0, missing: 3, unsupported: 1, omitted: 0 }
      return { playlistId: 7, name: 'one', added: 12, missing: 2, unsupported: 0, omitted: 4 }
    })
    expect(seen).toEqual(['/x/one.m3u8', '/x/empty.m3u', '/x/broken.m3u'])
    expect(summary).toEqual({ playlists: 1, added: 12, missing: 5, unsupported: 1, omitted: 4, empty: ['empty.m3u'], failed: ['broken.m3u'] })
  })
})
