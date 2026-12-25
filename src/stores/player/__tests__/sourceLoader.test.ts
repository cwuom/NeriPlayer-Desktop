import { createPinia, setActivePinia } from 'pinia'
import { ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { setModAudioPort, type ModAudioPort } from '@/modules/playback/mods/modAudio'
import { PlaybackFailure } from '@/modules/playback/playbackFailure'
import { playbackUrlResolver, type PlaybackResolution, type ResolvedPlaybackSource } from '@/modules/playback/playbackSource'
import type { TrackInfo } from '@/types/track'
import type { AudioInfo } from '@/modules/playback/playbackAudioInfo'
import {
  createPlaybackSourceLoader, showPlaybackNotice, type PlaybackSourceLoaderContext, type PlaybackSourceRequest,
} from '../sourceLoader'

type Args = Record<string, unknown>

const mocks = vi.hoisted(() => {
  // 语言设置在导入时就要读
  globalThis.localStorage ??= { getItem: () => null, setItem() {}, removeItem() {} } as unknown as Storage
  return {
    invoke: vi.fn<(command: string, args?: Args) => Promise<unknown>>(),
    recall: vi.fn<(key: string) => Promise<unknown>>(async () => null),
    remember: vi.fn(),
    downloaded: vi.fn<(id: string) => unknown>(() => undefined),
    toast: vi.fn(),
  }
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke, isTauri: () => false }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/modules/playback/playedQualityMemory', () => ({ recallPlayedQuality: mocks.recall, rememberPlayedQuality: mocks.remember }))
vi.mock('@/stores/download', () => ({ useDownloadStore: () => ({ getDownloadedTrack: mocks.downloaded }) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ show: mocks.toast }) }))

const track = (id: string, over: Partial<TrackInfo> = {}): TrackInfo => ({
  id, title: 'song', artist: 'artist', album: '', durationMs: 180_000, coverUrl: '', audioUrl: '', source: id.split(':')[0], ...over,
})
const netease = track('netease:1')
const found = (url: string, over: Partial<ResolvedPlaybackSource> = {}): ResolvedPlaybackSource => ({
  type: 'success', url, candidateUrls: [], cacheKey: 'key', source: 'netease', qualityKey: 'exhigh', ...over,
})
const settings = { neteaseQuality: 'exhigh', qqMusicQuality: 'high', biliQuality: 'high', youtubeQuality: 'high' }

let resolve: ReturnType<typeof vi.fn<(track: TrackInfo, settings: unknown, options: Args) => Promise<PlaybackResolution>>>
let opens: Record<string, (args: Args) => unknown>
let current: boolean
let ctx: ReturnType<typeof context>

function context() {
  return {
    currentTrack: ref<TrackInfo | null>(null), positionMs: ref(1_000), isPlaying: ref(true), isLoadingAudio: ref(false),
    queueSelectionNeedsPlayback: ref(false), play: vi.fn(), switchQualityOnResume: vi.fn(), playError: ref<string | null>('old'),
    audioInfo: ref<AudioInfo | null>(null), isPlayingFromDownload: ref(false), isPlayingFromCache: ref(false),
    currentStreamUrl: ref<string | null>(null), audioFileMutations: new Map(), setLoadedFromDownloadPath: vi.fn(),
    resetUrlResolveTime: vi.fn(), setResolvedStreamUrls: vi.fn(), rememberStreamQualities: vi.fn(), resetDecodedAudioInfo: vi.fn(),
    readLocalAudioInfo: vi.fn(), applyResolvedBiliVideoSkipTarget: vi.fn(),
    takePrefetchedPlaybackUrl: vi.fn<() => ResolvedPlaybackSource | null>(() => null),
    playbackSourceSettings: () => settings, hasCompleteCachedAudio: vi.fn(async () => false), currentRequestGeneration: () => 7,
  } satisfies PlaybackSourceLoaderContext
}

function load(song: TrackInfo, over: Partial<PlaybackSourceRequest> = {}) {
  const request: PlaybackSourceRequest = {
    track: song, token: 7, forceResolve: false, hadPlaybackSessionBeforeRequest: true, requestStarted: 0,
    transitionFadeOutMs: 10, transitionFadeInMs: 20, isCurrent: () => current,
    currentLoadStartPlan: () => ({ positionMs: 0, useCrossfade: false }) as never, markLoadStartApplied: vi.fn(), ...over,
  }
  return createPlaybackSourceLoader(ctx).loadPlaybackSource(request)
}

const opened = () => mocks.invoke.mock.calls.map(([command, args]) => [command, args?.url ?? args?.path]).filter(([, address]) => address)

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  setModAudioPort(null)
  mocks.recall.mockResolvedValue(null)
  mocks.downloaded.mockReturnValue(undefined)
  current = true
  ctx = context()
  opens = {}
  mocks.invoke.mockImplementation(async (command, args = {}) => {
    const answer = opens[String(args.url ?? args.path ?? command)]
    if (answer) return answer(args)
    return command === 'play_cached_audio_candidates' ? null : 1_000
  })
  resolve = vi.fn(async () => found('https://a.test/1'))
  vi.spyOn(playbackUrlResolver, 'resolve').mockImplementation(resolve as never)
  vi.spyOn(playbackUrlResolver, 'invalidate').mockImplementation(() => {})
})

const refuse = (message: string) => () => { throw new Error(message) }

describe('a song that is on this computer', () => {
  it('opens a local file without asking anyone', async () => {
    const song = track('local:1', { audioUrl: '/music/a.flac' })
    expect(await load(song)).toEqual({ dur: 1_000, playedFromPlaybackCache: false, playingPreviewClip: false })
    expect(opened()).toEqual([['play_file', '/music/a.flac']])
    expect(ctx.readLocalAudioInfo).toHaveBeenCalledWith('/music/a.flac', 7)
    expect([resolve.mock.calls.length, ctx.playError.value]).toEqual([0, null])

    await load(song, { currentLoadStartPlan: () => ({ positionMs: 0, useCrossfade: true }) as never })
    expect(mocks.invoke).toHaveBeenLastCalledWith('crossfade_file', {
      path: '/music/a.flac', durationHintMs: 180_000, fadeOutMs: 10, fadeInMs: 20, requestGeneration: 7,
    })
  })

  it('drops the file once another song was asked for', async () => {
    opens['/music/a.flac'] = () => { current = false; return 1 }
    expect(await load(track('local:1', { audioUrl: '/music/a.flac' }))).toBeNull()
    expect(ctx.readLocalAudioInfo).not.toHaveBeenCalled()
  })

  it('prefers the download and goes online when it is gone', async () => {
    mocks.downloaded.mockReturnValue({ filePath: '/d/a.mp3', durationMs: 5 })
    expect(await load(netease)).toMatchObject({ dur: 1_000 })
    expect([ctx.isPlayingFromDownload.value, resolve.mock.calls.length]).toEqual([true, 0])
    expect(ctx.setLoadedFromDownloadPath).toHaveBeenLastCalledWith('/d/a.mp3')

    opens['/d/a.mp3'] = refuse('missing')
    expect(await load(netease)).toMatchObject({ dur: 1_000 })
    expect(ctx.isPlayingFromDownload.value).toBe(false)
    expect(ctx.setLoadedFromDownloadPath).toHaveBeenLastCalledWith(null)
    expect(ctx.currentStreamUrl.value).toBe('https://a.test/1')

    opens['/d/a.mp3'] = () => { current = false; throw new Error('late') }
    expect(await load(netease)).toBeNull()
  })

  it('tells the skipper which part of a video was downloaded', async () => {
    mocks.downloaded.mockReturnValue({ filePath: '/d/v.m4a', durationMs: 5, album: 'Bilibili|42|BV1xx411c7mD' })
    await load(track('bilibili:BV1xx411c7mD:42', { album: 'Bilibili|42|BV1xx411c7mD' }))
    expect(ctx.applyResolvedBiliVideoSkipTarget).toHaveBeenCalledWith(expect.anything(), expect.objectContaining({ cid: 42 }), 7)
  })
})

describe('the kept copy', () => {
  const cached = { source: 'netease', qualityKey: 'exhigh', durationMs: 9 }

  it('plays without an address and shows the quality it really has', async () => {
    ctx.hasCompleteCachedAudio.mockResolvedValue(true)
    opens.play_cached_audio_candidates = () => cached
    mocks.recall.mockResolvedValue({ qualityKey: 'standard', codecLabel: 'MP3', bitrateKbps: 128 })
    expect(await load(netease)).toEqual({ dur: 9, playedFromPlaybackCache: true, playingPreviewClip: false })
    await vi.waitFor(() => expect(ctx.audioInfo.value).toMatchObject({ qualityKey: 'standard', codec: 'MP3', bitrate: 128 }))
    expect([ctx.isPlayingFromCache.value, resolve.mock.calls.length]).toEqual([true, 0])
  })

  it('is not trusted when it cannot be read, and not used when the song starts over', async () => {
    opens.play_cached_audio_candidates = refuse('disk')
    expect(await load(netease)).toMatchObject({ dur: 1_000, playedFromPlaybackCache: false })
    mocks.invoke.mockClear()
    await load(netease, { forceResolve: true })
    expect(mocks.invoke.mock.calls.map(([command]) => command).filter(command => command.startsWith('play_'))).toEqual(['play_url_streaming'])
    opens.play_cached_audio_candidates = () => { current = false; return cached }
    expect(await load(netease)).toBeNull()
  })
})

describe('a song from the network', () => {
  it('asks for the address while it looks for a kept copy, unless a whole copy is there', async () => {
    const steps: string[] = []
    opens.play_cached_audio_candidates = () => { steps.push('cache'); return null }
    resolve.mockImplementation(async () => { steps.push('address'); return found('https://a.test/1') })
    await load(netease)
    ctx.hasCompleteCachedAudio.mockResolvedValue(true)
    await load(netease)
    expect(steps).toEqual(['address', 'cache', 'cache', 'address'])
  })

  it('uses the address fetched ahead and remembers the quality', async () => {
    ctx.takePrefetchedPlaybackUrl.mockReturnValue(found('https://a.test/ahead', { codec: 'flac', bitrate: 900_000 }))
    await load(netease)
    expect([opened()[0][1], resolve.mock.calls.length]).toEqual(['https://a.test/ahead', 0])
    expect(mocks.remember).toHaveBeenCalledWith(expect.any(String), { qualityKey: 'exhigh', codecLabel: 'flac', bitrateKbps: 900, mimeType: undefined })
    expect(ctx.rememberStreamQualities).toHaveBeenCalledTimes(1)
  })

  it('tries the other addresses before it asks again', async () => {
    resolve.mockResolvedValue(found('https://a.test/1', { candidateUrls: ['https://a.test/1', 'https://a.test/2'] }))
    opens['https://a.test/1'] = refuse('HTTP 403 Forbidden')
    await load(netease)
    expect(ctx.currentStreamUrl.value).toBe('https://a.test/2')
    expect(ctx.setResolvedStreamUrls).toHaveBeenCalledWith(['https://a.test/2'])
    expect(resolve).toHaveBeenCalledTimes(1)
  })

  it('asks once more with the same quality when nothing opens', async () => {
    opens['https://a.test/1'] = refuse('decode')
    resolve.mockResolvedValueOnce(found('https://a.test/1')).mockResolvedValueOnce(found('https://a.test/fresh'))
    await load(netease)
    expect(playbackUrlResolver.invalidate).toHaveBeenCalledWith(netease, settings)
    expect(resolve).toHaveBeenLastCalledWith(netease, settings, { forceRefresh: true, purpose: 'refresh', modsFirst: true, requestGeneration: 7 })
    expect(ctx.currentStreamUrl.value).toBe('https://a.test/fresh')

    resolve.mockReset().mockResolvedValueOnce(found('https://a.test/1')).mockResolvedValueOnce({ type: 'failure', message: 'gone', retryable: false })
    await expect(load(netease)).rejects.toThrow('decode')
  })

  it('does not ask again when the server said no', async () => {
    opens['https://a.test/1'] = refuse('subsonic:forbidden')
    await expect(load(netease)).rejects.toThrow('subsonic:forbidden')
    expect(resolve).toHaveBeenCalledTimes(1)
  })

  it('ends with the playlist stream for YouTube', async () => {
    const youtube = track('youtube:abc')
    const from = (url: string, streamType: 'direct' | 'hls') => found(url, { source: 'youtube', streamType })
    opens['https://a.test/1'] = refuse('one')
    opens['https://a.test/2'] = refuse('two')
    resolve.mockResolvedValueOnce(from('https://a.test/1', 'direct')).mockResolvedValueOnce(from('https://a.test/2', 'direct'))
      .mockResolvedValueOnce(from('https://a.test/hls', 'hls'))
    await load(youtube)
    expect(resolve.mock.lastCall?.[2]).toMatchObject({ avoidDirect: true })
    expect(ctx.currentStreamUrl.value).toBe('https://a.test/hls')

    resolve.mockReset().mockResolvedValueOnce(from('https://a.test/1', 'direct')).mockResolvedValueOnce(from('https://a.test/2', 'hls'))
    await expect(load(youtube)).rejects.toThrow('two')
    resolve.mockReset().mockResolvedValueOnce(from('https://a.test/1', 'direct')).mockResolvedValueOnce(from('https://a.test/2', 'direct'))
      .mockResolvedValueOnce({ type: 'failure', message: 'no', retryable: false })
    await expect(load(youtube)).rejects.toThrow('two')
  })

  it('opens the copy on this computer that the source points to', async () => {
    resolve.mockResolvedValue(found('/music/same.flac', { source: 'local' }))
    await load(netease)
    expect(opened()).toEqual([['play_file', '/music/same.flac']])
    expect([ctx.currentStreamUrl.value, mocks.remember.mock.calls.length]).toEqual([null, 0])
    expect(ctx.setResolvedStreamUrls).toHaveBeenCalledWith([])
  })

  it('explains why there is no address', async () => {
    const reasonOf = async (answer: PlaybackResolution) => {
      resolve.mockResolvedValue(answer)
      const error = await load(netease).catch(given => given)
      return [error instanceof PlaybackFailure ? error.reason : null, error.message]
    }
    expect(await reasonOf({ type: 'requires_login' } as never)).toEqual(['requires_login', 'Playback requires login'])
    expect(await reasonOf({ type: 'waiting_for_authoritative_stream' } as never)).toEqual([null, 'Waiting for authoritative playback stream'])
    expect(await reasonOf({ type: 'failure', message: 'x', retryable: false })).toEqual(['url_error', 'x'])
    resolve.mockRejectedValue('lost')
    const cold = await load(netease).catch(given => given)
    expect(cold).toMatchObject({ reason: 'url_error', message: 'lost' })
  })

  it('stops wherever another song takes over', async () => {
    const youtube = track('youtube:abc')
    const leave = () => { current = false; throw new Error('late') }
    ctx.hasCompleteCachedAudio.mockImplementationOnce(async () => { current = false; return false })
    expect(await load(netease)).toBeNull()
    current = true
    resolve.mockImplementationOnce(async () => { current = false; return found('https://a.test/1') })
    expect(await load(netease)).toBeNull()
    expect(opened()).toEqual([])
    current = true
    opens['https://a.test/1'] = leave
    expect(await load(netease)).toBeNull()
    current = true
    opens['https://a.test/1'] = refuse('one')
    opens['https://a.test/2'] = leave
    resolve.mockResolvedValueOnce(found('https://a.test/1')).mockResolvedValueOnce(found('https://a.test/2'))
    expect(await load(youtube)).toBeNull()
    expect(ctx.currentStreamUrl.value).toBeNull()
  })
})

describe('with a mod', () => {
  const port = {
    chosenSettings: vi.fn((_track: TrackInfo, given: unknown) => given), chooseQuality: vi.fn(async () => {}), canReplace: vi.fn(() => false),
    limited: vi.fn<() => Promise<string | null>>(async () => null), recover: vi.fn<() => Promise<string | null>>(async () => null), describeQuality: vi.fn(() => null),
    revision: () => 'r', forgetQuality: vi.fn(),
  }
  beforeEach(() => {
    port.canReplace.mockReturnValue(false)
    port.limited.mockResolvedValue(null)
    port.recover.mockResolvedValue(null)
    setModAudioPort(port as unknown as ModAudioPort)
  })

  it('keeps the copy of the platform for when nothing else plays', async () => {
    port.canReplace.mockReturnValue(true)
    opens.play_cached_audio_candidates = () => ({ source: 'netease', qualityKey: 'exhigh', durationMs: 9 })
    expect(await load(netease)).toMatchObject({ dur: 1_000, playedFromPlaybackCache: false })
    resolve.mockResolvedValue({ type: 'failure', message: 'x', retryable: false })
    expect(await load(netease)).toMatchObject({ dur: 9, playedFromPlaybackCache: true })
    opens.play_cached_audio_candidates = () => null
    await expect(load(netease)).rejects.toThrow('x')
  })

  it('lets the mod turn down a preview', async () => {
    const preview = found('https://a.test/1', { isPreview: true, notice: { text: '只有一段', action: null } })
    resolve.mockResolvedValue(preview)
    expect(await load(netease)).toMatchObject({ playingPreviewClip: true, notice: { text: '只有一段' } })
    expect(mocks.remember).not.toHaveBeenCalled()
    port.limited.mockResolvedValue('skip')
    mocks.invoke.mockClear()
    await expect(load(netease)).rejects.toMatchObject({ details: { decision: 'skip', quiet: true } })
    expect(opened()).toEqual([])
  })

  it('asks about a preview that only turns up after asking for the address again', async () => {
    // YouTube 的歌也可能由模组换上一段试听
    const youtube = track('youtube:abc')
    const preview = (url: string) => found(url, { source: 'mod', isPreview: true })
    const whole = found('https://a.test/1', { source: 'youtube' })
    opens['https://a.test/1'] = refuse('decode')
    port.limited.mockClear().mockResolvedValue('stop')
    resolve.mockResolvedValueOnce(whole).mockResolvedValueOnce(preview('https://a.test/2'))
    await expect(load(youtube)).rejects.toMatchObject({ details: { decision: 'stop' } })
    const addresses = () => [...new Set(opened().map(([, url]) => url))]
    expect(addresses()).toEqual(['https://a.test/1'])
    // 改用 HLS 才变成试听的也要问
    opens['https://a.test/2'] = refuse('decode')
    mocks.invoke.mockClear()
    resolve.mockResolvedValueOnce(whole).mockResolvedValueOnce(found('https://a.test/2', { source: 'youtube' })).mockResolvedValueOnce(preview('https://a.test/hls'))
    await expect(load(youtube)).rejects.toMatchObject({ details: { decision: 'stop' } })
    expect(addresses()).toEqual(['https://a.test/1', 'https://a.test/2'])
    // 一开始就是试听、已经答应放的，不再问一遍
    port.limited.mockClear().mockResolvedValue('play')
    const clip = (url: string) => found(url, { isPreview: true })
    resolve.mockResolvedValueOnce(clip('https://a.test/1')).mockResolvedValueOnce(clip('https://a.test/3'))
    expect(await load(netease)).toMatchObject({ playingPreviewClip: true })
    expect(port.limited).toHaveBeenCalledTimes(1)
  })

  it('loads the song again with a new address when the mod says so', async () => {
    port.recover.mockResolvedValueOnce('retry')
    resolve.mockResolvedValueOnce({ type: 'failure', message: 'x', retryable: false })
    expect(await load(netease)).toMatchObject({ dur: 1_000 })
    expect(resolve.mock.calls.map(([, , options]) => options.purpose)).toEqual(['play', 'refresh'])
  })
})

describe('changing the quality', () => {
  it('plays the song again from where it was, or waits while it is paused', async () => {
    const { replayWithQuality } = createPlaybackSourceLoader(ctx)
    await replayWithQuality()
    expect(ctx.play).not.toHaveBeenCalled()
    ctx.currentTrack.value = netease
    await replayWithQuality()
    expect(ctx.play).toHaveBeenCalledWith(netease, 'local_safety', 1_000, true)
    ctx.isPlaying.value = false
    await replayWithQuality()
    expect(ctx.switchQualityOnResume).toHaveBeenCalledWith(netease)
    ctx.queueSelectionNeedsPlayback.value = true
    await replayWithQuality()
    expect([ctx.play.mock.calls.length, ctx.switchQualityOnResume.mock.calls.length]).toEqual([1, 1])
  })
})

describe('the preview hint', () => {
  it('uses the words of the mod when it has some', () => {
    showPlaybackNotice({ playingPreviewClip: false })
    showPlaybackNotice({ playingPreviewClip: false, notice: { text: null, action: null } })
    expect(mocks.toast).not.toHaveBeenCalled()
    showPlaybackNotice({ playingPreviewClip: true })
    showPlaybackNotice({ playingPreviewClip: true, notice: { text: '开通会员听完整版', action: null } })
    expect(mocks.toast.mock.calls).toEqual([['player.playback_preview_only', 'info', undefined], ['开通会员听完整版', 'info', undefined]])
  })
})
