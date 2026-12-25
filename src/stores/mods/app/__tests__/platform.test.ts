import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import type { ModAsk } from '@/modules/mods/host'
import { normalizeTrack } from '@/modules/playback/trackModel'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string, args: unknown[] = []) => [key, ...args].join(' ') } } }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ queue: [] }) }))
const auth = { netease: { loggedIn: true }, bilibili: { loggedIn: true }, youtube: { loggedIn: true } }
vi.mock('@/stores/auth', () => ({ useAuthStore: () => auth }))
const recommend = { homeFeedShelves: [], ensureHomeFeed: async () => {}, toggleLikeSong: vi.fn(async (_id: number, _liked: boolean) => true) }
vi.mock('@/stores/recommend', () => ({ useRecommendStore: () => recommend }))

const { useModsStore } = await import('../../index')
const { shareSong } = await import('../../songs')
const { answerModQuestion, askedQuestion } = await import('../questions')
const { platformOperations } = await import('../platform')
const { savedOperations } = await import('../saved')
const operations = { ...platformOperations, ...savedOperations }

const MOD = 'com.example.test'
const run = (name: string, input: Record<string, unknown> = {}, signal = new AbortController().signal) =>
  Promise.resolve().then(() => operations[name](input, { modId: MOD, modName: 'Test', signal } satisfies ModAsk)) as Promise<unknown>
const songJson = (id: number, name = `歌${id}`) => ({ id, name, ar: [{ name: '谁' }], al: { name: '辑', picUrl: 'http://p.example/1.jpg' }, dt: 200_000 })
const given = (id: number, name = `歌${id}`) => shareSong(normalizeTrack({ id: `netease:${id}`, title: name, artist: '谁', album: '辑', durationMs: 200_000, source: 'netease' }))
const sent = (command: string) => invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args as Record<string, unknown>)
const titles = (songs: unknown) => (songs as { title: string }[]).map(({ title }) => title)

const biliTrack = (id: string, artist = '') => ({ id: `bilibili:${id}`, title: id, artist, album: '', durationMs: 1, source: 'bilibili' })
const season = { id: 7, title: '合集', type: 21, mid: 99, upper: { name: 'UP' }, media_count: 2 }
let answers: Record<string, unknown> = {}

describe('platform accounts', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    useModsStore().mods = [modOf({ id: MOD, allowed: ['platform.read', 'platform.write', 'library.write'] })]
    Object.assign(auth, { netease: { loggedIn: true }, bilibili: { loggedIn: true }, youtube: { loggedIn: true } })
    recommend.toggleLikeSong.mockReset().mockResolvedValue(true)
    answers = {
      'get_user_playlists netease': { playlist: [
        { id: 1, name: '喜欢', trackCount: 2, specialType: 5, coverImgUrl: 'http://p.example/a.jpg' },
        { id: 2, name: '自建', trackCount: 3 },
        { id: 3, name: '别人的', trackCount: 4, subscribed: true, creator: { nickname: '某人' } },
      ] },
      'get_user_playlists bilibili': { data: { list: [{ id: 5, title: '收藏夹', media_count: 1 }], collected: [season] } },
      'get_user_playlists youtube': {},
      get_netease_playlist_detail: { code: 200, playlist: { tracks: [songJson(11), songJson(12)] } },
      get_album_detail: { code: 200, songs: [songJson(21)] },
      get_netease_song_detail: { code: 200, songs: [songJson(31)] },
      get_recommended_songs: { code: 200, data: { dailySongs: [songJson(41)] } },
      get_netease_home_section: { code: 200, recommend: [{ id: 51, name: '推荐', trackCount: 9 }] },
      get_user_stared_albums: { data: [{ id: 61, name: '专辑', artists: [{ name: '甲' }, { name: '乙' }], size: 10 }] },
    }
    invoke.mockReset().mockImplementation(async (command: string, args: Record<string, unknown> = {}) => {
      const given = answers[args.platform ? `${command} ${String(args.platform)}` : command]
      const answer: unknown = typeof given === 'function' ? given() : given
      if (answer instanceof Error) throw answer
      return answer
    })
  })

  it('names what each platform has', async () => {
    auth.youtube.loggedIn = false
    expect(await run('platform.list')).toEqual([
      { id: 'netease', name: 'settings.netease_account', signedIn: true },
      { id: 'bilibili', name: 'settings.bilibili_account', signedIn: true },
      { id: 'youtube', name: 'settings.youtube_account', signedIn: false },
    ])
    expect(await run('platform.offers', { platform: 'netease' })).toEqual(['playlists', 'albums', 'recommended', 'daily', 'cloud'])
    await expect(run('platform.offers', { platform: 'qq' })).rejects.toThrow('there is no platform called qq')
    await expect(run('platform.playlists', { platform: 'youtube' })).rejects.toThrow('not signed in to youtube')
  })

  it('reads the lists of a NetEase account', async () => {
    expect(await run('platform.playlists', { platform: 'netease' })).toEqual([
      { id: '1', title: '喜欢', songCount: 2, liked: true, coverUrl: 'https://p.example/a.jpg' },
      { id: '2', title: '自建', songCount: 3, liked: false, coverUrl: null },
    ])
    const shelf = (what: string) => run('platform.collections', { platform: 'netease', what })
    const savedAlbumPages = async (pages: number[][]) => {
      const left = pages.map((ids, index) => ({ data: ids.map(id => ({ id, name: `专辑${id}` })), hasMore: index < pages.length - 1 }))
      answers.get_user_stared_albums = () => left.shift()
      return (await shelf('albums') as { id: string }[]).map(({ id }) => id)
    }
    expect(await shelf('playlists')).toMatchObject([{ kind: 'playlist', id: '3', creator: '某人', editable: false }])
    expect(await shelf('albums')).toMatchObject([{ kind: 'album', id: '61', creator: '甲 / 乙', songCount: 10 }])
    expect(await shelf('recommended')).toMatchObject([{ kind: 'playlist', id: '51', title: '推荐' }])
    expect(await savedAlbumPages([[61, 62], [62, 63], [64]])).toEqual(['61', '62', '63', '64'])
    expect(invoke.mock.calls.filter(([command]) => command === 'get_user_stared_albums').slice(-3).map(([, args]) => args.offset)).toEqual([0, 2, 4])
    await expect(savedAlbumPages([[61, 62], [61, 62], [63]])).rejects.toThrow('did not send every album')
    answers.get_user_stared_albums = { code: 301 }
    await expect(shelf('albums')).rejects.toThrow('sent no list of albums')
    await expect(shelf('artists')).rejects.toThrow('netease has no artists to list, use one of playlists, albums, recommended')
    expect(titles(await run('platform.tracks', { platform: 'netease', what: 'daily' }))).toEqual(['歌41'])
    expect(titles(await run('platform.songs', { platform: 'netease', id: '2' }))).toEqual(['歌11', '歌12'])
    await expect(run('platform.songs', { platform: 'netease', id: '012' })).rejects.toThrow('012 is not a playlist')
    // 后面几批没取到，少了的歌不能当成被删掉的
    answers.get_netease_playlist_detail = { code: 200, playlist: { tracks: [songJson(11)] }, _neriTracksIncomplete: true }
    await expect(run('platform.songs', { platform: 'netease', id: '2' })).rejects.toThrow('did not send every song')
    answers['get_user_playlists netease'] = { code: 301 }
    await expect(run('platform.playlists', { platform: 'netease' })).rejects.toThrow('sent no list of playlists')
  })

  it('reads the whole cloud drive or says that it could not', async () => {
    const page = (ids: number[], hasMore: boolean) => ({
      songs: ids.map(id => ({ id, name: `歌${id}`, artist: '谁', album: '', durationMs: 1, coverUrl: '' })), consumed: ids.length, totalCount: 0,
      usedBytes: 0, maxBytes: 0, hasMore, fingerprint: ids.join(),
    })
    const cloud = () => run('platform.tracks', { platform: 'netease', what: 'cloud' })
    const usual = invoke.getMockImplementation()!
    const pages = (...given: ReturnType<typeof page>[]) => invoke.mockImplementation(async (command: string, args: { offset?: number }) =>
      (command === 'get_netease_cloud_page' ? given[Math.min(args.offset!, given.length - 1)] : usual(command, args)))
    pages(page([1], true), page([2], false))
    expect(titles(await cloud())).toEqual(['歌1', '歌2'])
    pages(page([1], true))
    await expect(cloud()).rejects.toThrow('did not send every page')
  })

  it('reads one song, one album and the lyrics of a song', async () => {
    const at = (name: string, input: Record<string, unknown>) => run(name, { platform: 'netease', ...input })
    expect(await at('platform.song', { id: '31' })).toMatchObject({ title: '歌31', source: 'netease' })
    expect(await at('platform.song', { id: '32' })).toBeNull()
    expect(titles(await at('platform.songsOf', { kind: 'album', id: '21' }))).toEqual(['歌21'])
    await expect(at('platform.songsOf', { kind: 'artist', id: '21' })).rejects.toThrow('the songs of artists on netease cannot be listed')
    answers.fetch_lyrics = { source: 'netease', lines: [{ time_ms: 0, text: '第一句', translation: null, words: [] }], raw: null }
    expect(await at('platform.lyrics', { id: '31' })).toMatchObject({ lyric: expect.stringContaining('第一句') })
    // 按歌名从别处找来的不算
    answers.fetch_lyrics = { source: 'lrclib', lines: [{ time_ms: 0, text: '别的', translation: null, words: [] }], raw: null }
    expect(await at('platform.lyrics', { id: '31' })).toBeNull()
    answers.fetch_lyrics = { source: 'youtube', lines: [{ time_ms: 0, text: 'first', translation: null, words: [] }], raw: null }
    expect(await run('platform.lyrics', { platform: 'youtube', id: 'abcdefghijk' })).toMatchObject({ lyric: expect.stringContaining('first') })
    answers.fetch_lyrics = { source: 'youtube', lines: [], raw: null }
    expect(await run('platform.lyrics', { platform: 'youtube', id: 'abcdefghijk' })).toBeNull()
    await expect(run('platform.lyrics', { platform: 'bilibili', id: 'BV1' })).rejects.toThrow('bilibili has no lyrics')
  })

  it('reads the folders, seasons and videos of a Bilibili account', async () => {
    const at = (name: string, input: Record<string, unknown> = {}) => run(name, { platform: 'bilibili', ...input })
    expect(await at('platform.playlists')).toMatchObject([{ id: '5', title: '收藏夹', liked: false }])
    expect(await at('platform.collections', { what: 'playlists' })).toMatchObject([{ id: 'season:7', title: '合集', creator: 'UP' }])
    answers.get_bili_favorite_folder = { info: { id: 5 }, tracks: [biliTrack('BV1')] }
    expect(titles(await at('platform.songs', { id: '5' }))).toEqual(['BV1'])
    answers.get_bili_favorite_folder = { info: { id: 5 }, tracks: [], missingPages: 1 }
    await expect(at('platform.songs', { id: '5' })).rejects.toThrow('did not send every page')
    const pages = [{ tracks: [biliTrack('BV2')], hasMore: true }, { tracks: [biliTrack('BV3', '别人')], hasMore: false }]
    invoke.mockImplementation(async (command: string, args: { platform?: string, page: number }) =>
      (command === 'get_bili_artist_collection' ? pages[args.page - 1] : answers[`${command} ${args.platform}`]))
    const videos = await at('platform.songsOf', { kind: 'playlist', id: 'season:7' }) as { title: string, artist: string }[]
    expect(videos.map(({ title, artist }) => [title, artist])).toEqual([['BV2', 'UP'], ['BV3', '别人']])
    expect(sent('get_bili_artist_collection')[0]).toEqual({ mid: 99, contentId: 7, kind: 'collection', page: 1 })
    await expect(at('platform.songsOf', { kind: 'playlist', id: 'season:8' })).rejects.toThrow('season:8 is not among the saved collections')
  })

  it('reads one video and the videos kept for later', async () => {
    const at = (name: string, input: Record<string, unknown> = {}) => run(name, { platform: 'bilibili', ...input })
    answers.get_bili_video_info = { bvid: 'BV9', title: '视频', owner: 'UP', duration: 12, cover: '' }
    expect(await at('platform.song', { id: '123' })).toMatchObject({ title: '视频', artist: 'UP', durationMs: 12_000 })
    expect(sent('get_bili_video_info')).toEqual([{ bvid: null, avid: 123 }])
    answers.get_bili_video_info = { bvid: '' }
    expect(await at('platform.song', { id: 'BV9' })).toBeNull()
    answers.get_bili_account_mid = null
    await expect(at('platform.tracks', { what: 'later' })).rejects.toThrow('not signed in to Bilibili')
    answers.get_bili_account_mid = 99
    answers.get_bili_watch_later = { tracks: [biliTrack('BV4')] }
    expect(titles(await at('platform.tracks', { what: 'later' }))).toEqual(['BV4'])
    answers.get_bili_watch_later = { tracks: [], missingPages: 1 }
    await expect(at('platform.tracks', { what: 'later' })).rejects.toThrow('did not send every page')
  })

  it('does not take half a YouTube list for a whole one', async () => {
    expect(await run('platform.playlists', { platform: 'youtube' })).toEqual([])
    answers['get_user_playlists youtube'] = { _neriContinuationIncomplete: true }
    await expect(run('platform.playlists', { platform: 'youtube' })).rejects.toThrow('did not send every page')
    answers.get_youtube_playlist_detail = { _neriContinuationIncomplete: true }
    await expect(run('platform.songs', { platform: 'youtube', id: 'PL1' })).rejects.toThrow('could not be read completely')
    expect(sent('get_youtube_playlist_detail')).toEqual([{ browseId: 'VLPL1' }])
    expect(await run('platform.collections', { platform: 'youtube', what: 'recommended' })).toEqual([])
  })

  it('finds the same song on another platform', async () => {
    const found = (title: string) => ({ id: 'youtube:x', title, artist: '谁', album: '辑', duration_ms: 200_000, source: 'youtube' })
    answers['search youtube'] = [found('歌11')]
    const own = shareSong(normalizeTrack(found('原来就有')))
    const [there, matched] = await run('platform.match', { platform: 'youtube', songs: [own, given(11)] }) as { song: { title: string }, sure: boolean }[]
    expect(there).toMatchObject({ song: { title: '原来就有' }, score: 100, sure: true })
    expect(matched).toMatchObject({ song: { title: '歌11' }, sure: true })
    // 有一首成了，没成的只写在它自己的位置上
    answers['search youtube'] = new Error('offline')
    expect(await run('platform.match', { platform: 'youtube', songs: [own, given(12)] })).toMatchObject([{ score: 100 }, { song: null, error: 'offline' }])
    await expect(run('platform.match', { platform: 'youtube', songs: [given(12)] })).rejects.toThrow('offline')
    expect(await run('songs.closest', { song: { title: '晴天', artist: '谁' }, candidates: [{ title: '雨天' }, { title: '晴天', artist: '谁' }] })).toMatchObject({ index: 1 })
    await expect(run('songs.closest', { song: { artist: '谁' }, candidates: [] })).rejects.toThrow('expected a song with a title')
  })

  it('likes at once, but takes a like back only after a yes', async () => {
    await run('platform.setLiked', { platform: 'netease', song: given(99), liked: true })
    expect(recommend.toggleLikeSong.mock.calls).toEqual([[99, true]])
    const off = run('platform.setLiked', { platform: 'netease', song: given(11), liked: false })
    await vi.waitFor(() => expect(askedQuestion.value?.title).toBe('mods.removal_liked'))
    answerModQuestion(true)
    await off
    expect(recommend.toggleLikeSong.mock.calls[1]).toEqual([11, false])
    await expect(run('platform.setLiked', { platform: 'netease', song: given(77), liked: false })).rejects.toThrow('1 of these songs are not in the playlist 喜欢')
    await expect(run('platform.setLiked', { platform: 'youtube', song: given(1), liked: true })).rejects.toThrow('look it up with neri.platform.match first')
    recommend.toggleLikeSong.mockResolvedValue(false)
    await expect(run('platform.setLiked', { platform: 'netease', song: given(99), liked: true })).rejects.toThrow('NetEase refused the change')
  })

  it('empties the liked songs one by one and says how many were done', async () => {
    recommend.toggleLikeSong.mockResolvedValueOnce(true).mockResolvedValue(false)
    const removing = run('platform.remove', { platform: 'netease', id: '1', songs: [given(11), given(12)] })
    await vi.waitFor(() => expect(askedQuestion.value?.title).toBe('mods.removal_playlist 喜欢 2'))
    answerModQuestion(true)
    await expect(removing).resolves.toBe(1)
    await expect(run('platform.remove', { platform: 'netease', id: '2', songs: [given(11)] })).rejects.toThrow('not available on the desktop app')
    await expect(run('platform.remove', { platform: 'netease', id: '3', songs: [given(11)] })).rejects.toThrow('3 is not one of the user\'s own playlists')
    await expect(run('platform.create', { platform: 'netease', title: '新' })).rejects.toThrow('creating a playlist on netease is not available')
  })

  it('adds songs to a NetEase playlist and passes on a refusal', async () => {
    const add = () => run('platform.add', { platform: 'netease', id: '2', songs: [given(98), given(99)] })
    const result = { added: 1, failed: 1, message: null, rejectionMessage: null }
    answers.sync_to_netease_playlist = result
    await expect(run('platform.add', { platform: 'bilibili', id: '5', songs: [given(99)] })).rejects.toThrow('is not a song from bilibili')
    await expect(add()).resolves.toBe(1)
    expect(sent('sync_to_netease_playlist')).toMatchObject([{ targetPlaylistId: 2 }])
    answers.sync_to_netease_playlist = { ...result, message: 'login_required' }
    await expect(add()).rejects.toThrow('not signed in to NetEase')
    answers.sync_to_netease_playlist = { ...result, added: 0, rejectionMessage: '歌单满了' }
    await expect(add()).rejects.toThrow('歌单满了')
    expect(sent('mod_report').map(({ message }) => message).join()).toContain('could not finish')
  })

  it('stops a write nobody waits for any more', async () => {
    const waiting = new AbortController()
    waiting.abort()
    await expect(run('platform.setLiked', { platform: 'netease', song: given(99), liked: true }, waiting.signal)).rejects.toThrow('cancelled')
    expect(recommend.toggleLikeSong).not.toHaveBeenCalled()
  })

  describe('saved in the app', () => {
    let shelf: Record<string, unknown>[] = []
    beforeEach(() => {
      shelf = [
        { id: '3', name: '别人的', source: 'netease', trackCount: 4, sortOrder: 1, tracks: [{ id: 'netease:11', title: '歌11', artist: '谁' }] },
        { id: '7', name: '合集', source: 'bili', trackCount: 2, sortOrder: 2, browseId: 'neri-bili:collection:99:7' },
        { id: '-1', name: '歌手', source: 'youtubeMusicArtist', trackCount: 0, sortOrder: 3, browseId: 'UC1' },
        { id: '-2', name: '列表', source: 'youtubeMusic', trackCount: 1, sortOrder: 4, browseId: 'VLPL1' },
        { id: '-3', name: '模组的', source: 'mod-playlist:x', trackCount: 1, sortOrder: 5, browseId: '1' },
      ]
      const usual = invoke.getMockImplementation()!
      invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
        if (command === 'list_favorite_playlists') return shelf
        if (command === 'set_playlist_favorite') {
          const { source, id, name, browseId = '', playlistId = '' } = args.playlist as Record<string, string>
          shelf = shelf.filter(item => item.name !== name)
          if (args.favorite) shelf = [...shelf, { source, id: id ?? '-9', name, browseId, playlistId }]
          return true
        }
        if (command === 'set_artist_favorite') {
          const artist = args.artist as Record<string, string>
          shelf = shelf.filter(item => item.name !== artist.name)
          if (args.following) shelf = [...shelf, artist]
          return true
        }
        return usual(command, args)
      })
    })

    it('lists them with the ids a mod knows', async () => {
      const all = await run('library.saved') as { platform: string, kind: string, id: string }[]
      expect(all.map(({ platform, kind, id }) => `${platform} ${kind} ${id}`)).toEqual([
        'youtube playlist PL1', 'youtube artist UC1', expect.stringMatching(/^bilibili playlist .*7$/), 'netease playlist 3',
      ])
      expect(await run('library.saved', { kind: 'artist' })).toHaveLength(1)
      expect(await run('library.isSaved', { platform: 'netease', kind: 'playlist', id: '3' })).toBe(true)
      expect(await run('library.isSaved', { platform: 'netease', kind: 'album', id: '3' })).toBe(false)
      expect(titles(await run('library.savedSongs', { platform: 'netease', kind: 'playlist', id: '3' }))).toEqual(['歌11'])
      await expect(run('library.savedSongs', { platform: 'netease', kind: 'playlist', id: '4' })).rejects.toThrow('4 is not saved in the app')
    })

    it('saves a list with its songs and takes it away again', async () => {
      const list = { platform: 'netease', kind: 'playlist', id: '2', title: ' 自建 ' }
      await run('library.save', list)
      const [{ playlist, tracks }] = sent('set_playlist_favorite') as { playlist: object, tracks: unknown[] }[]
      expect(playlist).toMatchObject({ source: 'netease', id: '2', name: '自建', trackCount: 2 })
      expect(tracks).toHaveLength(2)
      await run('library.unsave', list)
      expect(await run('library.isSaved', list)).toBe(false)
      // 本来就没有收藏时什么也不用做
      await run('library.unsave', list)
      expect(sent('set_playlist_favorite')).toHaveLength(2)
    })

    it('follows an artist and stops following them', async () => {
      const artist = { platform: 'youtube', kind: 'artist', id: 'UC2', title: '新歌手' }
      await run('library.save', artist)
      expect(sent('set_artist_favorite')[0]).toMatchObject({ following: true, artist: { source: 'youtubeMusicArtist', id: '', browseId: 'UC2' } })
      await run('library.unsave', artist)
      expect(sent('set_artist_favorite')[1]).toMatchObject({ following: false })
    })

    it('remembers where a season of Bilibili came from', async () => {
      answers.get_bili_artist_collection = { tracks: [biliTrack('BV1')], hasMore: false }
      shelf = []
      await expect(run('library.save', { platform: 'bilibili', kind: 'playlist', id: 'season:7', title: '合集' })).rejects.toThrow('it could not be saved')
      expect(sent('set_playlist_favorite')[0]).toMatchObject({ playlist: { source: 'bili', id: '7', biliKind: 'COLLECTION' } })
      await run('library.save', { platform: 'youtube', kind: 'playlist', id: 'PL2', title: '新列表' })
      expect(sent('set_playlist_favorite')[1]).toMatchObject({ playlist: { source: 'youtubeMusic', browseId: 'VLPL2', playlistId: 'PL2' } })
    })

    it('says what cannot be saved, or was not', async () => {
      await expect(run('library.save', { platform: 'bilibili', kind: 'album', id: '1', title: 'x' })).rejects.toThrow('the app cannot save albums from bilibili')
      useModsStore().mods = [modOf({ id: MOD, allowed: ['library.write'] })]
      await expect(run('library.save', { platform: 'netease', kind: 'playlist', id: '2', title: 'x' })).rejects.toThrow('also needs platform.read')
      const usual = invoke.getMockImplementation()!
      invoke.mockImplementation(async (command: string, args: unknown) => (command.startsWith('set_') ? true : usual(command, args)))
      await expect(run('library.save', { platform: 'netease', kind: 'artist', id: '9', title: 'x' })).rejects.toThrow('it could not be saved')
      await expect(run('library.unsave', { platform: 'netease', kind: 'playlist', id: '3' })).rejects.toThrow('it could not be removed')
    })
  })
})
