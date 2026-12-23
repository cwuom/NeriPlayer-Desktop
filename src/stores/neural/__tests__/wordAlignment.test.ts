import { createPinia, disposePinia, setActivePinia, type Pinia } from 'pinia'
import { reactive, shallowReactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { LyricLine, TrackInfo } from '@/types/track'
import type { AlignOutcome, AlignProgress } from '@/modules/neural/wordAlignment'
import { flushPromises } from '../../__tests__/storeTestUtils'
import { useWordAlignmentStore } from '../wordAlignment'

interface Request {
  lines: LyricLine[]
  song: { recording: string | null, offsetSource: string | null }
  generation: number
  lyricOffsetMs: number
  recalibrate: boolean
}

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  lowestQualityUrls: vi.fn(),
  recordingId: vi.fn(),
  stubs: {} as Record<'player' | 'settings' | 'lyrics' | 'offsets' | 'models' | 'lan', unknown>,
}))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: mocks.invoke,
  Channel: class { constructor(public onmessage: (value: unknown) => void) {} },
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.stubs.player }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => mocks.stubs.settings }))
vi.mock('@/stores/currentLyrics', () => ({ useCurrentLyricsStore: () => mocks.stubs.lyrics }))
vi.mock('@/stores/lan', () => ({ useLanStore: () => mocks.stubs.lan }))
vi.mock('@/stores/lyricOffset', () => ({ useLyricOffsetStore: () => mocks.stubs.offsets }))
vi.mock('../models', () => ({ useNeuralModelsStore: () => mocks.stubs.models }))
vi.mock('@/modules/lyrics/lyricsRequest', () => ({
  hasWordTimedLyrics: (lines: LyricLine[]) => lines.some(line => line.words.length > 1),
}))
vi.mock('@/modules/neural/lowestQuality', () => ({
  lowestQualityUrls: mocks.lowestQualityUrls, recordingId: mocks.recordingId,
}))
vi.mock('@/modules/playback/playbackRequest', () => ({ loadedPlaybackTrackKey: (track: TrackInfo) => `key:${track.id}` }))

const line = (text: string, words = 0): LyricLine => ({
  startMs: 0, durationMs: 1000, text, words: Array.from({ length: words }, () => ({ startMs: 0, durationMs: 1, text: 'x' })),
})
const song = (id: string) => ({ id, title: id, artist: '', album: '', durationMs: 1, coverUrl: '', audioUrl: '' }) as TrackInfo

const plain = [line('one'), line('two')]
const native = [line('one', 2), line('two', 2)]
const timed = [line('one', 3), line('two', 3)]

function setup() {
  const player = shallowReactive({
    currentTrack: song('a') as TrackInfo | null,
    hasPlaybackSession: true,
    isLoadingAudio: false,
    loadedPlaybackTrackKey: 'key:a' as string | null,
    generation: 1,
    loadedPlaybackGeneration: () => player.generation,
    audioInfo: { source: 'netease' },
    currentBiliVideoSkipTarget: null,
    playbackSourceSettings: () => ({ neteaseQuality: 'hires' }),
  })
  const settings = reactive({ lyricWordAlignmentEnabled: true })
  const lyrics = shallowReactive({
    sourceLines: plain, inUse: true, loading: false,
    applyWordTimes: vi.fn<(source: LyricLine[], lines: LyricLine[] | null) => void>(),
  })
  const offsets = reactive({
    user: 0, defaults: { netease: 250, lrclib: 0 } as Record<string, number>, source: 'netease',
    getUserOffsetMs: (_track: TrackInfo) => offsets.user, offsetSourceFor: () => offsets.source,
    effectiveOffsetMs: () => offsets.defaults[offsets.source] + offsets.user,
  })
  const models = reactive({ installed: true, support: { available: true }, isInstalled: () => models.installed, refresh: vi.fn() })
  const lan = reactive({ active: false })
  Object.assign(mocks.stubs, { player, settings, lyrics, offsets, models, lan })
  return { player, settings, lyrics, offsets, models, lan }
}

let pinia: Pinia
const runs: Array<{ request: Request, report: (progress: AlignProgress) => void, finish: (outcome: AlignOutcome) => void }> = []
const offers = () => mocks.invoke.mock.calls.filter(([name]) => name === 'offer_alignment_audio').map(([, args]) => args)
const count = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).length
const settle = () => vi.advanceTimersByTimeAsync(300)
const aligned: AlignOutcome = { status: 'aligned', lines: timed, trustedLines: 2, totalLines: 2 }

describe('word alignment store', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    pinia = createPinia()
    setActivePinia(pinia)
    runs.length = 0
    mocks.lowestQualityUrls.mockReset().mockResolvedValue(['https://low/a'])
    mocks.recordingId.mockReset().mockImplementation((track: TrackInfo) => `netease:${track.id}`)
    mocks.invoke.mockReset()
    mocks.invoke.mockImplementation((command: string, args: { request: Request, onProgress: { onmessage: (value: AlignProgress) => void } }) =>
      command === 'align_lyrics'
        ? new Promise(finish => { runs.push({ request: args.request, report: args.onProgress.onmessage, finish }) })
        : Promise.resolve())
  })
  afterEach(() => {
    disposePinia(pinia)
    vi.useRealTimers()
  })

  it('listens once the song is loaded and shows the result over the lyrics', async () => {
    const { player, lyrics } = setup()
    player.isLoadingAudio = true
    const store = useWordAlignmentStore()
    await settle()
    expect(runs).toHaveLength(0)
    player.isLoadingAudio = false
    await settle()
    expect(runs[0].request).toMatchObject({
      song: { recording: 'netease:a', offsetSource: 'netease' }, generation: 1, lyricOffsetMs: 250, recalibrate: false,
    })

    runs[0].report({ stage: 'waitingForCache' })
    expect(store.state).toEqual({ kind: 'waiting' })
    runs[0].report({ stage: 'listening', progress: 0.5 })
    expect(store.state).toEqual({ kind: 'listening', progress: 0.5 })
    runs[0].finish(aligned)
    await flushPromises()
    expect(lyrics.applyWordTimes).toHaveBeenCalledWith(plain, timed)
    expect(store.state).toEqual({ kind: 'aligned', trustedLines: 2, totalLines: 2, recalibrated: false })
    expect(count('stop_lyric_alignment')).toBe(0)
  })

  it('answers every request for a low quality copy, with fresh addresses from the second on', async () => {
    const { player } = setup()
    const store = useWordAlignmentStore()
    await settle()
    runs[0].report({ stage: 'needsCopy' })
    expect(store.state).toEqual({ kind: 'waiting' })
    await vi.advanceTimersByTimeAsync(999)
    expect(mocks.lowestQualityUrls).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(1)
    expect(mocks.lowestQualityUrls).toHaveBeenCalledWith(
      player.currentTrack, { source: 'netease', biliVideo: null }, { neteaseQuality: 'hires' },
      { refresh: false, isWanted: expect.any(Function) },
    )
    expect(offers()).toEqual([{ generation: 1, urls: ['https://low/a'] }])

    // 地址取不到；再找一次时没查出来也要说一声，后端才知道该不该再等
    mocks.lowestQualityUrls.mockRejectedValueOnce(new Error('offline'))
    runs[0].report({ stage: 'needsCopy' })
    await vi.advanceTimersByTimeAsync(1000)
    expect(mocks.lowestQualityUrls.mock.lastCall?.[3]).toMatchObject({ refresh: true })
    expect(offers()).toHaveLength(2)
    expect(offers()[1]).toEqual({ generation: 1, urls: null })

    runs[0].report({ stage: 'waitingForCache' })
    await vi.advanceTimersByTimeAsync(5000)
    expect(mocks.lowestQualityUrls).toHaveBeenCalledTimes(2)
  })

  it('waits for the playback cache on a metered network', async () => {
    setup()
    const store = useWordAlignmentStore()
    await settle()
    // 刚要去找地址，网络换成了计费的
    runs[0].report({ stage: 'needsCopy' })
    runs[0].report({ stage: 'metered' })
    expect(store.state).toEqual({ kind: 'metered' })
    await vi.advanceTimersByTimeAsync(60_000)
    expect(mocks.lowestQualityUrls).not.toHaveBeenCalled()

    // 换回了普通网络
    runs[0].report({ stage: 'needsCopy' })
    await vi.advanceTimersByTimeAsync(1000)
    expect(offers()).toHaveLength(1)
  })

  it('looks for no copy once the song is ready, and drops the answer of a skipped song', async () => {
    const { player, lyrics } = setup()
    useWordAlignmentStore()
    await settle()
    runs[0].report({ stage: 'needsCopy' })
    runs[0].report({ stage: 'listening', progress: 0.1 })
    await vi.advanceTimersByTimeAsync(1000)
    expect(mocks.lowestQualityUrls).not.toHaveBeenCalled()

    Object.assign(player, { currentTrack: song('b'), loadedPlaybackTrackKey: 'key:b', generation: 2 })
    lyrics.sourceLines = [...plain]
    await settle()
    runs[1].report({ stage: 'needsCopy' })
    let found: (urls: string[]) => void = () => {}
    mocks.lowestQualityUrls.mockReturnValueOnce(new Promise(resolve => { found = resolve }))
    await vi.advanceTimersByTimeAsync(1000)
    const { isWanted } = mocks.lowestQualityUrls.mock.lastCall![3]
    expect(isWanted()).toBe(true)
    Object.assign(player, { currentTrack: song('c'), loadedPlaybackTrackKey: 'key:c', generation: 3 })
    lyrics.sourceLines = [...plain]
    await settle()
    expect(isWanted()).toBe(false)
    found(['https://low/b'])
    await flushPromises()
    expect(offers()).toHaveLength(0)
  })

  it('takes the word times off when another recording of the song plays, not when only the quality changes', async () => {
    const { player, lyrics } = setup()
    useWordAlignmentStore()
    const reload = async () => {
      player.isLoadingAudio = true
      await flushPromises()
      player.isLoadingAudio = false
      await settle()
    }
    await settle()
    runs[0].finish(aligned)
    await flushPromises()
    await reload()
    expect(runs).toHaveLength(2)
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(plain, timed)

    mocks.recordingId.mockReturnValue('bilibili:BV1:2')
    await reload()
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(plain, null)
    // 本地文件认不出是哪份录音
    runs[2].finish(aligned)
    await flushPromises()
    mocks.recordingId.mockReturnValue(null)
    player.audioInfo = { source: 'local' }
    await reload()
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(plain, null)
  })

  it('does nothing without a model, a visible lyric view, a session or lyrics', async () => {
    const { player, settings, lyrics, models } = setup()
    models.installed = false
    useWordAlignmentStore()
    await settle()
    models.installed = true
    models.support = { available: false }
    await settle()
    models.support = { available: true }
    lyrics.inUse = false
    await settle()
    lyrics.inUse = true
    lyrics.sourceLines = []
    await settle()
    lyrics.sourceLines = plain
    // 删掉正在播放的歌：选中了下一首，引擎里还是原来那首
    player.currentTrack = song('b')
    await settle()
    player.currentTrack = song('a')
    settings.lyricWordAlignmentEnabled = false
    await settle()
    expect(runs).toHaveLength(0)
  })

  it('stops when the song changes and drops the late answer', async () => {
    const { player, lyrics } = setup()
    const store = useWordAlignmentStore()
    await settle()
    player.isLoadingAudio = true
    await flushPromises()
    expect(count('stop_lyric_alignment')).toBe(1)
    runs[0].report({ stage: 'listening', progress: 0.9 })
    runs[0].finish(aligned)
    await flushPromises()
    expect(lyrics.applyWordTimes).not.toHaveBeenCalled()
    expect(store.state).toEqual({ kind: 'idle' })
  })

  it('starts once when songs are skipped quickly', async () => {
    const { lyrics } = setup()
    useWordAlignmentStore()
    for (let index = 0; index < 5; index++) {
      lyrics.sourceLines = [line(`${index}`)]
      await vi.advanceTimersByTimeAsync(100)
    }
    await settle()
    expect(runs).toHaveLength(1)
    expect(runs[0].request.lines[0].text).toBe('4')
  })

  it('recalibrates lyrics that have their own word times and puts them back', async () => {
    const { lyrics } = setup()
    lyrics.sourceLines = native
    const store = useWordAlignmentStore()
    await settle()
    runs[0].finish({ status: 'nativeTimes' })
    await flushPromises()
    expect(store.state).toEqual({ kind: 'nativeTimes' })

    store.recalibrate()
    expect(runs[1].request.recalibrate).toBe(true)
    runs[1].finish(aligned)
    await flushPromises()
    expect(store.state).toMatchObject({ kind: 'aligned', recalibrated: true })

    store.restore()
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(native, null)
    expect(count('restore_lyric_times')).toBe(1)
    expect(store.state).toEqual({ kind: 'nativeTimes' })
  })

  it('drops the stored result when the offset changes over the original lyrics', async () => {
    const { player, offsets } = setup()
    useWordAlignmentStore()
    await settle()
    offsets.user = 500
    await flushPromises()
    expect(count('forget_lyric_alignment')).toBe(1)
    await settle()
    // 正在听的那次用的是旧偏移，重来
    expect(runs).toHaveLength(2)
    expect(runs[1].request.lyricOffsetMs).toBe(750)

    // 已经换上对齐结果：偏移是在它上面整体移动
    runs[1].finish(aligned)
    await flushPromises()
    offsets.user = 0
    await flushPromises()
    expect(count('forget_lyric_alignment')).toBe(1)

    // 换歌带来的偏移变化不算调整
    offsets.user = 100
    player.currentTrack = song('b')
    await flushPromises()
    expect(count('forget_lyric_alignment')).toBe(1)
  })

  it('starts over when the default offset of the lyric source changes meanwhile', async () => {
    const { offsets } = setup()
    useWordAlignmentStore()
    await settle()
    runs[0].report({ stage: 'needsCopy' })
    offsets.defaults.netease = 400
    await settle()
    expect(count('forget_lyric_alignment')).toBe(1)
    expect(runs).toHaveLength(2)
    expect(runs[1].request.lyricOffsetMs).toBe(400)

    // 别的来源的默认和这首歌无关；调过的歌改默认时，单曲偏移会反向补上，实际没变
    offsets.defaults.lrclib = 100
    await flushPromises()
    Object.assign(offsets, { user: -200, defaults: { ...offsets.defaults, netease: 600 } })
    await settle()
    expect(runs).toHaveLength(2)
  })

  it('looks again, dropping nothing, when the lyrics turn out to come from another source', async () => {
    const { offsets } = setup()
    useWordAlignmentStore()
    await settle()
    runs[0].finish(aligned)
    await flushPromises()
    offsets.source = 'lrclib'
    await flushPromises()
    expect(count('forget_lyric_alignment')).toBe(0)
    expect(runs).toHaveLength(2)
    expect(runs[1].request).toMatchObject({ song: { offsetSource: 'lrclib' }, lyricOffsetMs: 0 })
  })

  it('starts once after several offset changes in a row, even before the first start', async () => {
    const { offsets, lyrics } = setup()
    useWordAlignmentStore()
    const forgotten: Array<() => void> = []
    const align = mocks.invoke.getMockImplementation()!
    mocks.invoke.mockImplementation((command: string, args: never) => command === 'forget_lyric_alignment'
      ? new Promise<void>(resolve => { forgotten.push(resolve) })
      : align(command, args))
    offsets.user = 100
    await flushPromises()
    // 旧结果还没丢掉，不能先开始
    await settle()
    expect(runs).toHaveLength(0)
    forgotten[0]()
    await settle()
    expect(runs).toHaveLength(1)

    for (const user of [200, 300]) {
      offsets.user = user
      await flushPromises()
    }
    // 拖动时只丢一次
    expect(forgotten).toHaveLength(2)
    // 按旧偏移算的结果这时才到
    runs[0].finish(aligned)
    await settle()
    expect(lyrics.applyWordTimes).not.toHaveBeenCalled()
    expect(runs).toHaveLength(1)
    forgotten[1]()
    await settle()
    expect(runs).toHaveLength(2)
    expect(runs[1].request.lyricOffsetMs).toBe(550)
  })

  it('drops a stored result once while the offset is dragged with the feature off', async () => {
    const { settings, offsets, lyrics } = setup()
    settings.lyricWordAlignmentEnabled = false
    useWordAlignmentStore()
    for (const user of [100, 200, 300]) {
      offsets.user = user
      await flushPromises()
    }
    expect(count('forget_lyric_alignment')).toBe(1)
    // 另一份歌词另有结果；没丢成的下次还要丢
    lyrics.sourceLines = native
    mocks.invoke.mockRejectedValueOnce(new Error('ipc'))
    offsets.user = 400
    await flushPromises()
    offsets.user = 500
    await flushPromises()
    expect(count('forget_lyric_alignment')).toBe(3)
    expect(runs).toHaveLength(0)
  })

  it('goes on listening when only the translation arrives, and puts the result on the new lines', async () => {
    const { lyrics } = setup()
    lyrics.sourceLines = native
    const store = useWordAlignmentStore()
    await settle()
    runs[0].finish({ status: 'nativeTimes' })
    await flushPromises()
    store.recalibrate()
    runs[1].report({ stage: 'listening', progress: 0.5 })
    const translated = native.map(entry => ({ ...entry, translation: 't' }))
    lyrics.sourceLines = translated
    await settle()
    expect(runs).toHaveLength(2)
    expect(count('stop_lyric_alignment')).toBe(0)
    expect(store.state).toEqual({ kind: 'listening', progress: 0.5 })

    runs[1].finish(aligned)
    await flushPromises()
    expect(runs[2].request).toMatchObject({ recalibrate: true, lines: translated })
    runs[2].finish(aligned)
    await flushPromises()
    expect(runs).toHaveLength(3)
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(translated, timed)
    expect(store.state.kind).toBe('aligned')
  })

  it('does not listen again for a translation when the lyrics do not match', async () => {
    const { lyrics } = setup()
    const store = useWordAlignmentStore()
    await settle()
    lyrics.sourceLines = plain.map(entry => ({ ...entry, translation: 't' }))
    await flushPromises()
    runs[0].finish({ status: 'noMatch' })
    await settle()
    expect(runs).toHaveLength(1)
    expect(store.state).toEqual({ kind: 'noMatch' })
  })

  it('goes on recalibrating after the quality changed, but not for another song', async () => {
    const { player, lyrics } = setup()
    lyrics.sourceLines = native
    const store = useWordAlignmentStore()
    await settle()
    runs[0].finish({ status: 'nativeTimes' })
    await flushPromises()
    store.recalibrate()
    const reload = async (generation: number, lines: LyricLine[]) => {
      player.isLoadingAudio = true
      await flushPromises()
      Object.assign(player, { isLoadingAudio: false, generation })
      lyrics.sourceLines = lines
      await settle()
    }
    await reload(2, native)
    expect(runs[2].request).toMatchObject({ recalibrate: true, generation: 2 })
    await reload(3, [line('three', 2)])
    expect(runs[3].request.recalibrate).toBe(false)
    await reload(4, native)
    expect(runs[4].request.recalibrate).toBe(false)
  })

  it('starts over when the song was loaded again or the words were edited', async () => {
    const { player, lyrics } = setup()
    lyrics.sourceLines = native
    const store = useWordAlignmentStore()
    await settle()
    runs[0].finish({ status: 'nativeTimes' })
    await flushPromises()
    store.recalibrate()
    player.generation = 2
    lyrics.sourceLines = native.map(entry => ({ ...entry }))
    await settle()
    expect(runs[2].request).toMatchObject({ recalibrate: true, generation: 2 })
    // 手动改过逐字时间的是另一份歌词，不能又被换掉
    lyrics.sourceLines = native.map(entry => ({ ...entry, words: entry.words.map(word => ({ ...word, startMs: 5 })) }))
    await settle()
    expect(runs[3].request.recalibrate).toBe(false)
  })

  it('does not take the audio of an earlier song for the one a room plays', async () => {
    const { lan } = setup()
    lan.active = true
    useWordAlignmentStore()
    await settle()
    expect(mocks.recordingId).toHaveBeenLastCalledWith(expect.anything(), {})
    runs[0].report({ stage: 'needsCopy' })
    await vi.advanceTimersByTimeAsync(1_000)
    expect(mocks.lowestQualityUrls.mock.calls[0][1]).toEqual({})
  })

  it.each([
    ['stopped', (run: number) => runs[run].finish({ status: 'stopped' })],
    ['still listening', () => {}],
  ])('takes the times of an unknown recording off once it is loaded again: %s', async (_name, end) => {
    const { player, lyrics } = setup()
    mocks.recordingId.mockReturnValue(null)
    useWordAlignmentStore()
    await settle()
    runs[0].finish(aligned)
    await flushPromises()
    player.isLoadingAudio = true
    await flushPromises()
    Object.assign(player, { isLoadingAudio: false, generation: 2 })
    await settle()
    end(1)
    await flushPromises()
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(plain, null)
  })

  it('keeps recalibrating when the offset changes meanwhile', async () => {
    const { lyrics, offsets } = setup()
    lyrics.sourceLines = native
    const store = useWordAlignmentStore()
    await settle()
    runs[0].finish({ status: 'nativeTimes' })
    await flushPromises()
    store.recalibrate()
    offsets.user = 500
    await settle()
    expect(runs).toHaveLength(3)
    expect(runs[2].request).toMatchObject({ recalibrate: true, lyricOffsetMs: 750 })
  })

  it('drops the earlier word times when another source of the song does not match', async () => {
    const { lyrics } = setup()
    const store = useWordAlignmentStore()
    await settle()
    runs[0].finish({ status: 'noMatch' })
    await flushPromises()
    expect(store.state).toEqual({ kind: 'noMatch' })
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(lyrics.sourceLines, null)
  })

  it('takes the word times off when turned off', async () => {
    const { settings, lyrics } = setup()
    useWordAlignmentStore()
    await settle()
    runs[0].finish(aligned)
    await flushPromises()
    settings.lyricWordAlignmentEnabled = false
    await flushPromises()
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(plain, null)
  })

  it('reports a failed call and asks again whether the model is there', async () => {
    const { models, lyrics } = setup()
    const store = useWordAlignmentStore()
    await settle()
    runs[0].finish({ status: 'notInstalled' })
    await flushPromises()
    expect(models.refresh).toHaveBeenCalled()
    mocks.invoke.mockRejectedValueOnce(new Error('ipc'))
    lyrics.sourceLines = [line('three')]
    await settle()
    expect(store.state).toEqual({ kind: 'modelFailed' })
    expect(lyrics.applyWordTimes).toHaveBeenLastCalledWith(lyrics.sourceLines, null)
  })
})
