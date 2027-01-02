import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, reactive } from 'vue'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { setHookSubscribers } from '@/modules/mods/hooks'
import { runModOperation } from '@/modules/mods/host'
import { PlaybackFailure } from '@/modules/playback/playbackFailure'
import { fakePlaybackDislikes } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true, convertFileSrc: (path: string) => path }))
vi.mock('@tauri-apps/api/event', () => ({ listen: async () => () => {} }))
vi.mock('@tauri-apps/plugin-dialog', () => ({}))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string, args: unknown[] = []) => [key, ...args].join(' ') } } }))

const song = (id: string): TrackInfo => ({ id, title: id, artist: '谁', album: '', durationMs: 60_000, coverUrl: '', audioUrl: '' })
const start = () => ({
  currentTrack: null as TrackInfo | null, queue: [] as TrackInfo[], queueIndex: 0, queueEpoch: 0, isPlaying: false, isLoadingAudio: false,
  positionMs: 0, durationMs: 60_000, repeatMode: 'off', shuffleEnabled: false, playbackSpeed: 1, volume: 0.5, sleepTimerMode: null, sleepTimerTotalMs: 0,
  lastSeekCommand: { seq: 0, positionMs: 0, source: 'local' }, audioEffectsOutputDevice: 'system_default', heartbeatEnabled: false,
  currentLyrics: [], currentStreamUrl: '', audioInfo: null as unknown, livePositionMs: () => position,
})
const dislikes = fakePlaybackDislikes((): TrackInfo[] => player.queue, (): number => player.queueIndex)
const player = reactive({
  ...start(),
  ...dislikes.player,
  addToQueueNext: vi.fn(), addToQueueEnd: vi.fn(), rearrangeQueue: vi.fn(), relabelTracks: vi.fn(),
})
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => ({ isInSession: false, roomId: null }) }))
const liked = reactive({
  isLoaded: false, readable: true, likedPlaylistId: 7 as number | null, likedTracks: [] as TrackInfo[],
  loadLikedPlaylist: async () => { liked.isLoaded = liked.readable },
})
vi.mock('@/stores/likedSongs', () => ({ useLikedSongsStore: () => liked }))
const lyrics = reactive({ lines: [] as object[], loading: false, acquire: () => () => {} })
vi.mock('@/stores/currentLyrics', () => ({ useCurrentLyricsStore: () => lyrics }))
vi.mock('@/stores/lyricOffset', () => ({ useLyricOffsetStore: () => ({ effectiveOffsetMs: () => 0 }) }))
let position = 0

const { useSettingsStore } = await import('@/stores/settings')
const { useTrackMoodsStore } = await import('@/stores/trackMoods')
const { useModsStore } = await import('../../index')
const { shareSong } = await import('../../songs')
const { installModApp } = await import('../../app')
const { reportCompleted, reportDownloaded, reportFailed } = await import('../gates')

const answers = new Map<string, (input: Record<string, never>) => unknown>()
const told = (hook: string) => invoke.mock.calls
  .filter(([command, args]) => command === 'mod_emit' && (args as { hook: string }).hook === hook)
  .map(([, args]) => JSON.parse((args as { value: string }).value) as Record<string, unknown>)

async function install(...names: string[]) {
  useModsStore().mods = [modOf({
    allowed: ['player.read', 'playback.modify', 'metadata.modify', 'library.read', 'downloads'], contributions: { events: names, hooks: names } as never,
  })]
  await nextTick()
}

let stop = () => {}
describe('everything mods can do with the app', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.useFakeTimers()
    vi.stubGlobal('document', Object.assign(new EventTarget(), { visibilityState: 'visible' }))
    Object.assign(player, start())
    dislikes.disliked.clear()
    dislikes.settled.length = 0
    position = 0
    Object.assign(liked, { isLoaded: false, readable: true, likedPlaylistId: 7, likedTracks: [] })
    ;[player.addToQueueNext, player.addToQueueEnd, player.rearrangeQueue].forEach(mock => mock.mockReset())
    answers.clear()
    invoke.mockReset().mockImplementation(async (command: string, args: { method: string, input: string }) => {
      if (command === 'get_home_local_playlists') return []
      if (command === 'get_playlist_tracks') return liked.likedTracks
      return command === 'mod_call' ? JSON.stringify(answers.get(args.method)?.(JSON.parse(args.input) as never) ?? null) : null
    })
    setHookSubscribers(() => useModsStore().running)
    stop = installModApp()
  })
  afterEach(() => {
    stop()
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  async function play(...ids: string[]) {
    player.queue = ids.map(song)
    Object.assign(player, { currentTrack: player.queue[0], isPlaying: true, queueEpoch: player.queueEpoch + 1 })
    await nextTick()
    await vi.advanceTimersByTimeAsync(5_000)
  }

  it('talks to nobody while no mod is there', async () => {
    await play('a', 'b')
    player.volume = 0.1
    await vi.advanceTimersByTimeAsync(5_000)
    expect(invoke).not.toHaveBeenCalled()
  })

  describe('the start of the app', () => {
    const starts = () => invoke.mock.calls.filter(([command]) => command === 'mod_report_start').length
    const show = async (visibilityState: string) => {
      Object.assign(document, { visibilityState })
      document.dispatchEvent(new Event('visibilitychange'))
      await nextTick()
    }

    it('is reported once, when the mods are there and the app is on screen', async () => {
      await show('hidden')
      useModsStore().ready = true
      await nextTick()
      expect(starts()).toBe(0)
      await show('visible')
      expect(starts()).toBe(1)
      await show('hidden')
      await show('visible')
      await install('app.started')
      expect(starts()).toBe(1)
    })

    it('waits for the mods', async () => {
      await nextTick()
      expect(starts()).toBe(0)
      useModsStore().ready = true
      await nextTick()
      expect(starts()).toBe(1)
    })

    it('counts a song that plays while the window is hidden', async () => {
      await show('hidden')
      useModsStore().ready = true
      await play('a')
      expect(starts()).toBe(1)
    })
  })

  it('tells when the next part of a video starts, although both share one id', async () => {
    // 播放历史里的多集视频就是这样
    await install('player.track')
    await play('bilibili:1', 'bilibili:1')
    player.queue.forEach((track, index) => Object.assign(track, { playlistKey: `k${index}`, title: `第 ${index + 1} 集` }))
    await nextTick()
    const before = told('player.track').length
    Object.assign(player, { currentTrack: player.queue[1], queueIndex: 1 })
    await nextTick()
    expect(told('player.track').slice(before)).toMatchObject([{ song: { title: '第 2 集' } }])
  })

  it('tells only what was asked for, and nothing after it was stopped', async () => {
    await install('player.track', 'volume.changed')
    await play('a', 'b')
    expect(told('player.track')).toHaveLength(1)
    expect(told('player.track')[0]).toMatchObject({ song: { title: 'a' } })
    // 刚订阅时说一次现在的样子，之后变了才说
    expect(told('volume.changed')).toEqual([{ volume: 0.5 }])
    player.volume = 0.2
    await vi.advanceTimersByTimeAsync(10)
    expect(told('volume.changed')).toEqual([{ volume: 0.5 }, { volume: 0.2 }])
    expect(told('queue.changed')).toEqual([])
    stop()
    player.volume = 0.9
    await play('c')
    expect(told('player.track')).toHaveLength(1)
    expect(told('volume.changed')).toHaveLength(2)
  })

  it('lets a mod arrange the queue around the song that plays', async () => {
    await install('queue.transform')
    // 只把另外两首倒过来，没有写正在放的那首
    answers.set('queue.transform', ({ songs }) => ({ songs: (songs as unknown[]).slice(1).reverse() }))
    await play('a', 'b', 'c')
    const [, arranged] = player.rearrangeQueue.mock.calls[0] as [unknown, TrackInfo[]]
    expect(arranged.map(({ id }) => id)).toEqual(['a', 'c', 'b'])
  })

  it('leaves a queue alone when nothing was changed or the answer is broken', async () => {
    await install('queue.transform')
    await play('a', 'b')
    answers.set('queue.transform', () => ({ songs: 'x' }))
    await play('a', 'c')
    expect(invoke.mock.calls.filter(([, args]) => (args as { method?: string })?.method === 'queue.transform')).toHaveLength(2)
    expect(player.rearrangeQueue).not.toHaveBeenCalled()
  })

  it('puts the song a mod chose next, and asks for more at the end only', async () => {
    await install('player.beforeNext', 'queue.ending')
    answers.set('player.beforeNext', () => shareSong(player.queue[2]))
    answers.set('queue.ending', () => ({ songs: [shareSong(player.queue[0])] }))
    await play('a', 'b', 'c')
    expect(player.addToQueueNext.mock.calls.map(([track]) => (track as TrackInfo).id)).toEqual(['c'])
    expect(invoke.mock.calls.filter(([, args]) => (args as { method?: string })?.method === 'queue.ending')).toEqual([])
    Object.assign(player, { currentTrack: player.queue[2], queueIndex: 2 })
    await nextTick()
    await vi.advanceTimersByTimeAsync(5_000)
    expect(invoke.mock.calls.filter(([, args]) => (args as { method?: string })?.method === 'queue.ending')).toHaveLength(1)
    // 已经在队列里的不再加一次
    expect(player.addToQueueEnd).not.toHaveBeenCalled()
  })

  it('does not take disliked songs from a mod, and asks once more when one is freed', async () => {
    await install('queue.ending')
    dislikes.disliked.add('b').add('new').add('other')
    answers.set('queue.ending', () => ({ songs: [shareSong(song('new'))] }))
    const asked = () => invoke.mock.calls.filter(([, args]) => (args as { method?: string })?.method === 'queue.ending')
    // 后面只剩要跳过的歌，就已经是结尾
    await play('a', 'b')
    expect(asked()).toHaveLength(1)
    expect(player.addToQueueEnd).not.toHaveBeenCalled()
    expect(dislikes.settled).toEqual([['new']])
    dislikes.disliked.delete('other')
    await vi.advanceTimersByTimeAsync(5_000)
    expect(asked()).toHaveLength(1)
    dislikes.disliked.delete('new')
    await vi.advanceTimersByTimeAsync(5_000)
    expect(asked()).toHaveLength(2)
    expect(player.addToQueueEnd.mock.calls.map(([track]) => (track as TrackInfo).id)).toEqual(['new'])
  })

  it('leaves the next song alone when the user already decided', async () => {
    await install('player.beforeNext', 'queue.ending')
    answers.set('player.beforeNext', () => shareSong(player.queue[1]))
    answers.set('queue.ending', () => ({ songs: [shareSong(song('new'))] }))
    const asked = () => invoke.mock.calls.filter(([, args]) => (args as { method?: string })?.method === 'player.beforeNext').map(([, args]) => JSON.parse((args as { input: string }).input) as { next: unknown })
    player.repeatMode = 'one'
    await play('a', 'b')
    expect(asked()).toEqual([])
    Object.assign(player, { repeatMode: 'off', shuffleEnabled: true })
    await play('c', 'd')
    // 随机播放时还不知道下一首是哪首
    expect(asked().map(({ next }) => next)).toEqual([null])
    player.shuffleEnabled = false
    await play('e', 'f')
    // 选的就是本来的下一首，不用动
    expect(player.addToQueueNext.mock.calls).toHaveLength(1)
  })

  it('tells where the user moved to, but not what the app did itself', async () => {
    await install('player.seeked')
    await play('a')
    const seek = async (command: object, over: object = {}) => {
      Object.assign(player, { lastSeekCommand: { seq: player.lastSeekCommand.seq + 1, positionMs: 1_234.4, source: 'local', ...command }, ...over })
      await nextTick()
    }
    await seek({})
    expect(told('player.seeked')).toMatchObject([{ song: { title: 'a' }, positionMs: 1_234 }])
    await seek({ fromPlaybackStart: true })
    await seek({ source: 'remote_sync' })
    await seek({}, { playbackSpeed: 1.5 })
    expect(told('player.seeked')).toHaveLength(1)
  })

  it('tells the quality once the new stream is there', async () => {
    await install('player.quality', 'output.changed', 'timer.changed')
    await play('a')
    expect(told('player.quality')).toEqual([])
    expect(told('output.changed')).toEqual([{ output: 'other' }])
    Object.assign(player, { currentStreamUrl: 'http://127.0.0.1/a', audioInfo: { source: 'netease', qualityKey: 'lossless', codec: 'flac', bitrate: 900 }, audioEffectsOutputDevice: 'AirPods Pro' })
    await vi.advanceTimersByTimeAsync(1_000)
    expect(told('player.quality')).toMatchObject([{ song: { title: 'a' }, quality: 'lossless', codec: 'flac', bitrateKbps: 900, preview: null }])
    expect(told('output.changed').at(-1)).toEqual({ output: 'bluetooth' })
  })

  it('tells what cannot be seen in the state: errors, the end of a song, a finished download', async () => {
    await install('player.error', 'player.completed', 'download.finished')
    reportFailed(song('a'), new PlaybackFailure('requires_login', 'x'), 'x')
    reportFailed(song('b'), new Error('x'), 'x')
    reportCompleted(song('a'), 59_999.6)
    reportDownloaded(song('a'))
    expect(told('player.error').map(({ reason }) => reason)).toEqual(['login', 'playback'])
    expect(told('player.completed')).toMatchObject([{ song: { title: 'a' }, durationMs: 60_000 }])
    expect(told('download.finished')).toHaveLength(1)
  })

  it('tells the line that is sung, and sleeps until the next one', async () => {
    lyrics.lines = [{ startMs: 0, endMs: 1_000, text: '第一句', words: [] }, { startMs: 2_000, endMs: 3_000, text: '第二句', words: [] }]
    await install('lyrics.line')
    await play('a')
    expect(told('lyrics.line').map(({ text }) => text)).toEqual(['第一句'])
    position = 2_100
    await vi.advanceTimersByTimeAsync(5_000)
    expect(told('lyrics.line').map(({ text }) => text)).toEqual(['第一句', '第二句'])
    player.currentTrack = null
    await vi.advanceTimersByTimeAsync(10)
    expect(told('lyrics.line')).toHaveLength(2)
  })

  it('writes the line that is sung where the system shows the song, and takes it back', async () => {
    const written = () => invoke.mock.calls.filter(([command]) => command === 'update_media_metadata')
      .map(([, args]) => [(args as { title: string }).title, (args as { artist: string }).artist])
    lyrics.lines = [
      { startMs: 0, durationMs: 1_000, text: '第一句', translation: 'one', words: [] }, { startMs: 2_000, durationMs: 0, text: ' ', words: [] },
    ]
    player.audioEffectsOutputDevice = 'AirPods Pro'
    answers.set('notification.text', ({ song, line, translation, output }) =>
      (output === 'bluetooth' && line ? { title: `${line as string}\n${translation as string}`, subtitle: (song as { title: string }).title } : null))
    await install('notification.text')
    await play('a')
    expect(written()).toEqual([['第一句 one', 'a']])
    // 间奏时写回原来的，只写一次
    position = 2_100
    await vi.advanceTimersByTimeAsync(5_000)
    expect(written().slice(1)).toEqual([['a', '谁']])
    player.isPlaying = false
    position = 0
    await play('b')
    expect(written().at(-1)).toEqual(['第一句 one', 'b'])
    // 模组关掉以后不留它写的字
    useModsStore().mods = []
    await vi.advanceTimersByTimeAsync(10)
    expect(written().at(-1)).toEqual(['b', '谁'])
    player.currentTrack = null
    lyrics.lines = []
  })

  it('tells what was learned about a song, again only when it changed', async () => {
    const calm = { bpm: 92, moods: [{ name: 'calm', share: 1, energy: 0.14, brightness: 0.5 }], tags: ['民谣'] }
    const known: Record<string, unknown> = {}
    const usual = invoke.getMockImplementation()!
    invoke.mockImplementation(async (command: string, args: { track: TrackInfo }) =>
      (command === 'get_song_analysis' ? known[args.track.id] ?? null : usual(command, args) as unknown))
    await install('audio.analysis')
    await play('a')
    expect(told('audio.analysis')).toEqual([])
    // 放了一会儿才认出来
    known.a = calm
    const moods = useTrackMoodsStore()
    moods.learned++
    await vi.advanceTimersByTimeAsync(10)
    expect(told('audio.analysis')).toMatchObject([{ song: { title: 'a' }, climaxes: [], ...calm }])
    moods.learned++
    await vi.advanceTimersByTimeAsync(10)
    expect(told('audio.analysis')).toHaveLength(1)
    // 用户关掉识别以后什么都不说
    useSettingsStore().trackMoodEnabled = false
    known.a = { ...calm, bpm: 184 }
    moods.learned++
    await vi.advanceTimersByTimeAsync(10)
    expect(told('audio.analysis')).toHaveLength(1)
  })

  it('tells which song was liked, but not the ones that were liked before', async () => {
    liked.likedTracks = [song('a')]
    await install('library.favorite')
    await vi.advanceTimersByTimeAsync(10)
    liked.likedTracks = [song('a'), song('b')]
    await vi.advanceTimersByTimeAsync(2_000)
    expect(told('library.favorite')).toMatchObject([{ song: { title: 'b' }, favorite: true }])
    liked.likedTracks = [song('b')]
    await vi.advanceTimersByTimeAsync(2_000)
    expect(told('library.favorite').at(-1)).toMatchObject({ song: { title: 'a' }, favorite: false })
  })

  it('tells about the very first favorite, but does not take unreadable favorites for none', async () => {
    liked.likedPlaylistId = null
    await install('library.favorite')
    await vi.advanceTimersByTimeAsync(10)
    Object.assign(liked, { likedPlaylistId: 7, likedTracks: [song('a')] })
    await vi.advanceTimersByTimeAsync(2_000)
    expect(told('library.favorite')).toMatchObject([{ song: { title: 'a' }, favorite: true }])
    await install()
    Object.assign(liked, { isLoaded: false, readable: false, likedPlaylistId: null, likedTracks: [] })
    await install('library.favorite')
    await vi.advanceTimersByTimeAsync(10)
    // 后来读成了，里面的是早就收藏的
    Object.assign(liked, { readable: true, likedPlaylistId: 7, likedTracks: [song('a'), song('b')] })
    await vi.advanceTimersByTimeAsync(2_000)
    expect(told('library.favorite')).toHaveLength(1)
  })

  it('answers operations until it is stopped', async () => {
    await install()
    const asking = { modId: 'com.example.test', modName: 'Test', signal: new AbortController().signal }
    expect(await runModOperation('audio.listenState', {}, asking)).toEqual({ live: false, reason: 'unsupported' })
    stop()
    await expect(runModOperation('audio.listenState', {}, asking)).rejects.toThrow()
  })
})
