import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, reactive } from 'vue'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { modTrackId } from '@/modules/mods/songRef'
import type { InstalledMod } from '@/modules/mods/types'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string, args: unknown[] = []) => [key, ...args].join(' ') } } }))
vi.mock('@tauri-apps/plugin-dialog', () => ({}))

const MOD = 'com.example.test'
const song = (id: string): TrackInfo => ({
  id: modTrackId(MOD, id)!, title: `歌 ${id}`, artist: '谁', album: '', durationMs: 60_000, coverUrl: '', audioUrl: '', source: 'mod',
})
const player = reactive({ currentTrack: null as TrackInfo | null, isPlaying: false, positionMs: 0 })
const liked = reactive({
  isLoaded: true, likedPlaylistId: 1 as number | null, likedTracks: [] as { id: string }[],
  loadLikedPlaylist: async () => true,
  isTrackLiked: (track: TrackInfo) => liked.likedTracks.some(({ id }) => id === track.id),
  async toggleTrack(track: TrackInfo) {
    liked.likedTracks = liked.isTrackLiked(track) ? liked.likedTracks.filter(({ id }) => id !== track.id) : [...liked.likedTracks, track]
    return true
  },
})
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
vi.mock('@/stores/likedSongs', () => ({ useLikedSongsStore: () => liked }))

const { useModsStore } = await import('../index')
const { installModAccountSync } = await import('../accountSync')

const source = { name: '平台', methods: ['like', 'liked', 'played'], login: null } as unknown as InstalledMod['contributions']['source']
const modWith = (synced: string[]) => modOf({ id: MOD, allowed: ['source'], contributions: { source }, over: { synced } })
let theirs = new Set<string>()

function answer(command: string, args: Record<string, unknown> = {}): unknown {
  if (command === 'get_playlist_tracks') return liked.likedTracks
  if (command !== 'mod_call') return null
  const input = JSON.parse(args.input as string) as { song?: { id: string }, liked?: boolean, songs?: { id: string }[] }
  if (args.method === 'source.liked') return JSON.stringify(input.songs!.map(({ id }) => theirs.has(id)))
  if (args.method === 'source.like') theirs[input.liked ? 'add' : 'delete'](input.song!.id)
  return 'null'
}
const calls = (method: string) => invoke.mock.calls
  .filter(([command, args]) => command === 'mod_call' && (args as { method: string }).method === method)
  .map(([, args]) => JSON.parse((args as { input: string }).input) as unknown)

describe('what is shared with a platform account', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.useFakeTimers()
    vi.stubGlobal('document', Object.assign(new EventTarget(), { visibilityState: 'visible' }))
    invoke.mockReset().mockImplementation(async (command: string, args: Record<string, unknown>) => answer(command, args))
    theirs = new Set()
    Object.assign(player, { currentTrack: null, isPlaying: false, positionMs: 0 })
    Object.assign(liked, { isLoaded: true, likedPlaylistId: 1, likedTracks: [] })
    return () => vi.useRealTimers()
  })

  it('stays silent until the user turns it on', async () => {
    useModsStore().mods = [modWith([])]
    liked.likedTracks = [song('1')]
    const stop = installModAccountSync()
    player.currentTrack = song('2')
    await vi.advanceTimersByTimeAsync(5_000)
    expect(invoke).not.toHaveBeenCalled()
    stop()
  })

  it('keeps the favorites of both sides together', async () => {
    useModsStore().mods = [modWith(['likes'])]
    theirs = new Set(['playing'])
    liked.likedTracks = [song('1')]
    const stop = installModAccountSync()
    await vi.advanceTimersByTimeAsync(0)
    expect(calls('source.like')).toEqual([{ song: expect.objectContaining({ id: '1', title: '歌 1' }) as unknown, liked: true }])

    player.currentTrack = song('playing')
    await vi.advanceTimersByTimeAsync(2_500)
    expect(liked.isTrackLiked(song('playing'))).toBe(true)
    liked.likedTracks = []
    await vi.advanceTimersByTimeAsync(0)
    expect(theirs.size).toBe(0)

    useModsStore().mods = [modWith([])]
    await nextTick()
    invoke.mockClear()
    liked.likedTracks = [song('9')]
    await vi.advanceTimersByTimeAsync(5_000)
    expect(calls('source.like')).toEqual([])
    stop()
  })

  it('leaves the favorites alone when it was turned off before the platform answered', async () => {
    let reply = () => {}
    const waiting = new Promise<void>((resolve) => { reply = resolve })
    invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
      if (command === 'mod_likes') return '{"account":"0\\n","shared":["1"]}'
      if (args?.method === 'source.liked') await waiting
      return answer(command, args)
    })
    useModsStore().mods = [modWith(['likes'])]
    liked.likedTracks = [song('1')]
    const stop = installModAccountSync()
    await vi.advanceTimersByTimeAsync(0)
    expect(calls('source.liked')).toHaveLength(1)
    useModsStore().mods = [modWith([])]
    await nextTick()
    reply()
    await vi.advanceTimersByTimeAsync(5_000)
    expect(liked.likedTracks).toHaveLength(1)
    stop()
  })

  it('says once why the platform refused', async () => {
    const { useToastStore } = await import('@/stores/toast')
    const show = vi.spyOn(useToastStore(), 'show')
    let refusal: unknown = { message: 'too many', code: null }
    invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
      if ((args as { method?: string } | undefined)?.method === 'source.like') throw refusal
      return answer(command, args)
    })
    useModsStore().mods = [modWith(['likes'])]
    liked.likedTracks = [song('1'), song('2')]
    const stop = installModAccountSync()
    await vi.advanceTimersByTimeAsync(0)
    expect(show.mock.calls).toEqual([['mods.like_failed 平台', 'info']])
    refusal = { message: 'the sign-in has expired, please sign in again', code: 'account-expired' }
    liked.likedTracks = [...liked.likedTracks, song('3')]
    await vi.advanceTimersByTimeAsync(0)
    expect(show).toHaveBeenCalledTimes(2)
    expect(show.mock.lastCall?.[0]).toBe('平台: mods.failure_expired')
    stop()
  })

  it('never takes unreadable favorites for an empty list', async () => {
    invoke.mockImplementation(async (command: string, args: Record<string, unknown>) =>
      command === 'mod_likes' ? '{"account":"0\\n","shared":["1","2"]}' : answer(command, args))
    useModsStore().mods = [modWith(['likes'])]
    Object.assign(liked, { isLoaded: false, likedPlaylistId: null })
    const stop = installModAccountSync()
    await vi.advanceTimersByTimeAsync(5_000)
    expect(calls('source.like')).toEqual([])
    stop()
  })

  it('brings in a like of the platform when nothing was a favorite yet', async () => {
    useModsStore().mods = [modWith(['likes'])]
    liked.likedPlaylistId = null
    theirs = new Set(['1'])
    const stop = installModAccountSync()
    player.currentTrack = song('1')
    await vi.advanceTimersByTimeAsync(5_000)
    expect(liked.likedTracks.map(({ id }) => id)).toEqual([song('1').id])
    expect(calls('source.like')).toEqual([])
    stop()
  })

  it('reports a song once it is over, to its own platform only', async () => {
    useModsStore().mods = [modWith(['plays'])]
    const stop = installModAccountSync()
    const now = vi.spyOn(performance, 'now').mockReturnValue(0)
    Object.assign(player, { currentTrack: song('1'), isPlaying: true })
    now.mockReturnValue(20_000)
    player.positionMs = 20_000
    player.currentTrack = { ...song('2'), id: 'netease:2' }
    await vi.advanceTimersByTimeAsync(0)
    expect(calls('source.played')).toEqual([{ song: expect.objectContaining({ id: '1' }) as unknown, playedMs: 20_000, completed: false }])
    now.mockReturnValue(60_000)
    player.positionMs = 40_000
    player.currentTrack = null
    await vi.advanceTimersByTimeAsync(0)
    expect(calls('source.played')).toHaveLength(1)
    stop()
  })
})
