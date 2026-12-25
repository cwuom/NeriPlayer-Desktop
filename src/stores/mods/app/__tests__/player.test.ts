import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive } from 'vue'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { TrackInfo } from '@/types/track'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke, isTauri: () => true }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
const song = (id: string): TrackInfo => normalizeTrack({ id: `netease:${id}`, title: `歌${id}`, artist: '谁', album: '', durationMs: 60_000, source: 'netease' })
const calls = {
  resume: vi.fn(), pause: vi.fn(), togglePlayPause: vi.fn(), next: vi.fn(), previous: vi.fn(), seekTo: vi.fn(), setSpeed: vi.fn(),
  playQueueItem: vi.fn(), toggleShuffle: vi.fn(),
  toggleRepeatMode: vi.fn(() => { player.repeatMode = { off: 'all', all: 'one', one: 'off' }[player.repeatMode]! }),
  setVolume: vi.fn((volume: number) => { player.volume = volume }),
  playAll: vi.fn((songs: TrackInfo[]) => { player.queue = songs; return true }),
  addToQueueNext: vi.fn((track: TrackInfo) => { player.queue = [player.queue[0], track, ...player.queue.slice(1)] }),
  addToQueueEnd: vi.fn((track: TrackInfo) => { player.queue = [...player.queue, track] }),
}
const start = () => ({
  currentTrack: null as TrackInfo | null, queue: [] as TrackInfo[], queueIndex: 0, isPlaying: true, durationMs: 0, repeatMode: 'off', shuffleEnabled: false,
  playbackSpeed: 1, volume: 0.5, currentStreamUrl: '', audioInfo: null as unknown, livePositionMs: () => 1_234.6,
})
const player = reactive({ ...start(), ...calls })
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
const room = { isInSession: false }
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => room }))
const release = vi.fn()
const lyrics = { pending: false, lines: [{ startMs: 1_000, text: '第一句', words: [] }], acquire: () => release }
vi.mock('@/stores/currentLyrics', () => ({ useCurrentLyricsStore: () => lyrics }))

const { useModsStore } = await import('../../index')
const { setLanTakeover } = await import('@/stores/player/lanTakeover')
const { shareSong } = await import('../../songs')
const { playerOperations: operations, queueIsShared, startedQueue } = await import('../player')

const run = (name: string, input: Record<string, unknown> = {}) => Promise.resolve()
  .then(() => operations[name](input, { modId: 'com.example.test', modName: 'Test', signal: new AbortController().signal }))
const given = (...ids: string[]) => ids.map(id => shareSong(song(id)))
const queued = () => player.queue.map(({ title }) => title)

describe('what mods do to the player', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    useModsStore().mods = [modOf({ allowed: ['player.read', 'player.control'] })]
    Object.assign(player, start())
    room.isInSession = false
    setLanTakeover(null)
    Object.values(calls).forEach(call => call.mockClear())
    invoke.mockReset().mockResolvedValue([])
  })

  it('says what is playing, and the limit of this song only', async () => {
    expect(await run('player.current')).toMatchObject({ song: null, positionMs: 1_235, durationMs: 0, preview: null, reason: null })
    Object.assign(player, { currentTrack: song('1'), audioInfo: { limit: { kind: 'preview', reason: null, message: '试听', preview: { startMs: 5, endMs: 30_000 } } } })
    // 新的地址还没到，限制是上一首的
    expect(await run('player.current')).toMatchObject({ song: { title: '歌1' }, durationMs: 60_000, preview: null, message: null })
    player.currentStreamUrl = 'http://127.0.0.1/1'
    expect(await run('player.current')).toMatchObject({ preview: { startMs: 5, endMs: 30_000 }, message: '试听' })
    expect(await run('player.queue')).toEqual({ items: [], index: -1 })
    player.queue = [song('1')]
    expect(await run('player.queue')).toMatchObject({ items: [{ title: '歌1' }], index: 0 })
  })

  it('reads the lyrics and lets go of them', async () => {
    expect(await run('player.lyrics')).toBeNull()
    player.currentTrack = song('1')
    expect(await run('player.lyrics')).toEqual({ lyric: '[00:01.000]第一句', translated: null, romanized: null })
    expect(release).toHaveBeenCalledOnce()
  })

  it('waits for lyrics that are still being looked up', async () => {
    vi.useFakeTimers()
    const { lines } = lyrics
    Object.assign(lyrics, { pending: true, lines: [] })
    player.currentTrack = song('1')
    const answer = run('player.lyrics')
    await vi.advanceTimersByTimeAsync(300)
    Object.assign(lyrics, { pending: false, lines })
    await vi.advanceTimersByTimeAsync(100)
    vi.useRealTimers()
    expect(await answer).toMatchObject({ lyric: '[00:01.000]第一句' })
  })

  it('presses the buttons without waiting for them', async () => {
    for (const name of ['play', 'pause', 'toggle', 'next', 'previous']) expect(await run(`player.${name}`)).toBeNull()
    for (const call of [calls.resume, calls.pause, calls.togglePlayPause, calls.next, calls.previous]) expect(call).toHaveBeenCalledOnce()
    await run('player.seek', { positionMs: -5 })
    expect(calls.seekTo).toHaveBeenCalledWith(0)
    await expect(run('player.seek', {})).rejects.toThrow('invalid position')
  })

  it('sets the modes, and leaves them alone when they already are right', async () => {
    await run('player.repeat', { mode: 'one' })
    expect([player.repeatMode, calls.toggleRepeatMode.mock.calls.length]).toEqual(['one', 2])
    await expect(run('player.repeat', { mode: 'twice' })).rejects.toThrow('unknown repeat mode')
    await run('player.shuffle', { enabled: false })
    expect(calls.toggleShuffle).not.toHaveBeenCalled()
    await run('player.shuffle', { enabled: true })
    expect(calls.toggleShuffle).toHaveBeenCalledOnce()
    await run('player.speed', { speed: 1.5 })
    expect(calls.setSpeed).toHaveBeenCalledWith(1.5)
    await expect(run('player.speed', { speed: 5 })).rejects.toThrow('between 0.25 and 4.0')
    const setMode = vi.fn()
    setLanTakeover({ setMode } as never)
    await run('player.repeat', { mode: 'off' })
    expect(setMode).toHaveBeenCalledWith('off', false)
    expect(queueIsShared()).toBe(true)
  })

  it('starts a queue at the song that was meant, although one before it is unknown', async () => {
    const [first, second] = given('1', '2')
    await run('player.playSongs', { songs: [first, { source: 'local', id: 'x' }, second], index: 2 })
    expect(calls.playAll.mock.calls[0].slice(1, 2)).toEqual(['netease:2'])
    expect(startedQueue.take(player.queue)).toBe(true)
    await expect(run('player.playSongs', { songs: [{ source: 'local', id: 'x' }] })).rejects.toThrow('unknown song')
    calls.playAll.mockReturnValueOnce(false)
    await run('player.playSongs', { songs: [first] })
    expect(startedQueue.take([song('1')])).toBe(false)
  })

  it('adds songs in the given order and counts the ones that went in', async () => {
    expect(await run('player.enqueue', { songs: given('1', '2'), next: false })).toBe(2)
    expect(await run('player.enqueue', { songs: given('3', '4'), next: true })).toBe(2)
    expect(await run('player.enqueue', { songs: given('5'), next: false })).toBe(1)
    expect(queued()).toEqual(['歌1', '歌3', '歌4', '歌2', '歌5'])
    calls.addToQueueEnd.mockImplementationOnce(() => {})
    expect(await run('player.enqueue', { songs: given('6'), next: false })).toBe(0)
    await run('player.skipTo', { index: 4 })
    expect(calls.playQueueItem).toHaveBeenCalledWith(4)
    await expect(run('player.skipTo', { index: 5 })).rejects.toThrow('the queue has no song 5')
    await expect(run('player.skipTo', { index: 0.5 })).rejects.toThrow('missing argument: index')
  })

  it('turns the volume up in small steps, and only on this computer', async () => {
    expect(await run('player.setVolume', { value: 0.2 })).toBe(0.2)
    expect(await run('player.setVolume', { value: 1 })).toBe(0.3)
    expect(await run('player.setVolume', { value: 1 })).toBe(0.3)
    expect(await run('player.volume')).toBe(0.3)
    expect(calls.setVolume).toHaveBeenCalledTimes(2)
    setLanTakeover({} as never)
    await expect(run('player.setVolume', { value: 0.1 })).rejects.toThrow('another device')
  })
})
