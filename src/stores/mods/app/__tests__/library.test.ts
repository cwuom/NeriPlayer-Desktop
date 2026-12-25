import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive } from 'vue'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import type { ModAsk } from '@/modules/mods/host'
import { modTrackId } from '@/modules/mods/songRef'
import type { InstalledMod } from '@/modules/mods/types'
import { normalizeTrack } from '@/modules/playback/trackModel'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string, args: unknown[] = []) => [key, ...args].join(' ') } } }))
const liked = reactive({
  isReady: true, on: true,
  loadLikedPlaylist: async () => true, isTrackLiked: () => liked.on,
  toggleTrack: async () => { liked.on = !liked.on; return true },
})
vi.mock('@/stores/likedSongs', () => ({ useLikedSongsStore: () => liked }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ queue: [] }) }))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => ({ netease: { loggedIn: false } }) }))

const { useModsStore } = await import('../../index')
const { shareSong } = await import('../../songs')
const { answerModQuestion, askedQuestion } = await import('../questions')
const { libraryOperations: operations } = await import('../library')

const MOD = 'com.example.test'
const record = (id: string, title: string) => ({ id, title, artist: '谁', album: '', duration_ms: 1_000, cover_url: '', url: '' })
const own = modTrackId(MOD, '1')!
/** 模组手里的歌都是应用给它的 */
const given = (id: string) => shareSong(normalizeTrack(tracks.find(track => track.id === id)))
let tracks: ReturnType<typeof record>[] = []
const playlists = [
  { id: -1001, name: '我喜欢的音乐', track_count: 1, cover_url: null },
  { id: 5, name: '路上', track_count: 2, cover_url: null },
]
const ask = (): ModAsk => ({ modId: MOD, modName: 'Test', signal: new AbortController().signal })
const run = (name: string, input: Record<string, unknown> = {}) => Promise.resolve(operations[name](input, ask()))
const sent = (command: string) => invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args as Record<string, unknown>)
const source = { name: '平台', methods: ['like'], login: null } as unknown as InstalledMod['contributions']['source']

describe('what mods do to the playlists', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    useModsStore().mods = [modOf({ id: MOD, allowed: ['source', 'library.read', 'library.write'], contributions: { source }, over: { synced: ['likes'] } })]
    tracks = [record('netease:1', '一'), record('netease:2', '二'), record(own, '三')]
    Object.assign(liked, { on: true, isReady: true, toggleTrack: async () => { liked.on = !liked.on; return true } })
    invoke.mockReset().mockImplementation(async (command: string) => {
      if (command === 'get_home_local_playlists') return playlists
      if (command === 'get_playlist_tracks') return tracks
      return command === 'add_tracks_to_playlist' ? 1 : true
    })
  })

  it('lists them with ids as text', async () => {
    const all = await run('library.playlists') as { id: string, favorites: boolean }[]
    expect(all.map(({ id, favorites }) => [id, favorites])).toEqual(expect.arrayContaining([['-1001', true], ['5', false]]))
  })

  it('leaves the playlists of the app alone', async () => {
    await expect(run('library.rename', { id: '-1001', title: 'x' })).rejects.toThrow('belongs to the app')
    await expect(run('library.delete', { id: '-1001' })).rejects.toThrow('belongs to the app')
    await expect(run('library.songs', { id: '404' })).rejects.toThrow('there is no such playlist')
  })

  it('deletes a playlist only after the user agreed', async () => {
    const refused = run('library.delete', { id: '5' })
    await vi.waitFor(() => expect(askedQuestion.value?.title).toBe('mods.consent_delete_playlist 路上'))
    answerModQuestion(false)
    await expect(refused).rejects.toMatchObject({ code: 'declined' })
    expect(sent('delete_playlist')).toEqual([])
    const agreed = run('library.delete', { id: '5' })
    await vi.waitFor(() => expect(askedQuestion.value).not.toBeNull())
    answerModQuestion(true)
    await agreed
    expect(sent('delete_playlist')).toEqual([{ id: 5 }])
  })

  it('moves the given songs to the front and keeps the others in order', async () => {
    await run('library.reorder', { id: '5', songs: [given(own)] })
    expect(sent('reorder_playlist_tracks')[0]).toEqual({
      playlistId: 5, orderedKeys: [own, 'netease:1', 'netease:2'], expectedKeys: ['netease:1', 'netease:2', own],
    })
  })

  it('touches only the part of a video it was given', async () => {
    const part = (cid: string) => ({
      ...record('bilibili:170001', `第 ${cid} 集`), album: cid ? `Bilibili|${cid}|BV17x411w7KC` : 'Bilibili', source: 'bilibili', playlist_key: `k${cid}`,
      sync_payload: { channelId: 'bilibili', audioId: '170001', ...(cid ? { subAudioId: cid } : {}) },
    })
    const listed = [part('11'), part('22'), part('')]
    tracks = [record('netease:1', '一'), ...listed]
    const whole = normalizeTrack(part(''))
    // 从同步来的播放历史放起的，编号里没有是哪一集，和整个视频的一样
    const playing = { ...normalizeTrack(part('22')), id: whole.id }
    const [givenPart, givenWhole] = [shareSong(playing), shareSong(whole)]
    expect([givenPart.partId, givenWhole.partId]).toEqual(['22', undefined])
    await run('library.remove', { id: '5', songs: [givenPart] })
    await run('library.reorder', { id: '5', songs: [givenPart] })
    expect(sent('remove_tracks_from_playlist')).toEqual([{ playlistId: 5, trackIds: ['k22'] }])
    expect(sent('reorder_playlist_tracks')[0].orderedKeys).toEqual(['k22', 'netease:1', 'k11', 'k'])
    // 放过以后播放器在这首歌上记下了是哪一集，模组手里的仍是整个视频
    whole.album = 'Bilibili|11|BV17x411w7KC'
    whole.syncPayload = { ...whole.syncPayload, subAudioId: '11' }
    await run('library.remove', { id: '5', songs: [givenWhole] })
    expect(sent('remove_tracks_from_playlist')[1]).toEqual({ playlistId: 5, trackIds: ['k'] })
  })

  it('asks before a removed favorite is also removed from the account', async () => {
    const removing = run('library.remove', { id: '-1001', songs: [given(own)] })
    await vi.waitFor(() => expect(askedQuestion.value?.message).toContain('mods.removal_note 平台'))
    answerModQuestion(true)
    await removing
    expect(sent('remove_tracks_from_playlist')).toEqual([{ playlistId: -1001, trackIds: [own] }])
  })

  it('makes a playlist with songs in it, or an empty one', async () => {
    const usual = invoke.getMockImplementation()!
    invoke.mockImplementation(async (command: string, args: unknown) => (command === 'create_playlist' ? { id: 9 } : usual(command, args)))
    expect(await run('library.create', { title: '新的', songs: [given('netease:1')] })).toBe('9')
    expect(sent('add_tracks_to_playlist')).toMatchObject([{ playlistId: 9, tracks: [{ title: '一' }] }])
    expect(await run('library.create', { title: '空的' })).toBe('9')
    expect(sent('add_tracks_to_playlist')).toHaveLength(1)
    // 一首都认不出来时不留下空歌单
    await expect(run('library.create', { title: '不行', songs: [{ source: 'local', id: 'x' }] })).rejects.toThrow('unknown song')
    expect(sent('create_playlist')).toHaveLength(2)
  })

  it('changes the heart of a song, and asks when the account follows', async () => {
    await run('library.setFavorite', { song: given('netease:1'), favorite: true })
    expect(liked.on).toBe(true)
    const removing = run('library.setFavorite', { song: given(own), favorite: false })
    await vi.waitFor(() => expect(askedQuestion.value?.message).toContain('mods.removal_note 平台'))
    // 问的时候用户自己点掉了，不能再点回来
    liked.on = false
    answerModQuestion(true)
    await removing
    expect(liked.on).toBe(false)
    liked.isReady = false
    liked.toggleTrack = async () => false
    await expect(run('library.setFavorite', { song: given('netease:1'), favorite: true })).rejects.toThrow('the library could not be changed')
  })

  it('does not ask when the account has nothing to do with it', async () => {
    await run('library.remove', { id: '-1001', songs: [given('netease:1')] })
    await run('library.remove', { id: '5', songs: [given(own)] })
    // 没有打开同步
    useModsStore().mods = useModsStore().mods.map(mod => ({ ...mod, synced: [] }))
    await run('library.setFavorite', { song: given(own), favorite: false })
    expect(askedQuestion.value).toBeNull()
    expect(liked.on).toBe(false)
  })
})
