import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, reactive, ref } from 'vue'
import type { LyricLine, TrackInfo } from '@/types/track'
import { lyricSourceOf, rememberLyricSource } from '@/modules/lyrics/lyricSource'
import { autoSearchTitleOf } from '@/modules/lyrics/autoLyricConfirm'
import { setModLyrics } from '@/modules/lyrics/modLyrics'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { createInvokeRouter, deferred, flushPromises } from './storeTestUtils'

interface Fetched { lines: LyricLine[]; source: string; searchTitle?: string | null }

interface PlayerStub {
  hasPlaybackSession: boolean
  currentTrack: TrackInfo | null
  isLoadingAudio: boolean
  loadedPlaybackTrackKey: string | null
  durationMs: number
  downloadedTrackForPlayback: (track: TrackInfo) => { filePath: string } | null
}

interface SettingsStub {
  defaultLyricSource: string
  preferWordTimedLyrics: boolean
  biliCcSubtitleEnabled: boolean
  biliCcSubtitleLanguage: string
  biliCcSubtitleAiFallback: boolean
}

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('./storeTestUtils').createInvokeRouter> | null,
  player: null as PlayerStub | null,
  settings: null as SettingsStub | null,
  cached: [] as Array<(track: TrackInfo) => LyricLine[] | null>,
  saved: [] as Array<[string, string[]]>,
  automatic: null as null | ((track: TrackInfo, preferWordTimed: boolean) => Promise<{ lines: LyricLine[]; source: string; searchTitle?: string | null }>),
  preferred: null as null | ((track: TrackInfo, source: string) => Promise<{ lines: LyricLine[]; source: string } | null>),
  subtitles: null as null | ((track: TrackInfo) => Promise<{ lines: LyricLine[]; source: string } | null>),
  wordTimed: null as null | (() => Promise<{ lines: LyricLine[]; source: string }>),
  flights: [] as unknown[][],
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => mocks.settings }))
vi.mock('@/modules/lyrics/lyricsCache', () => ({
  // 依次消费排好的缓存应答，用完后回落到最后一个
  getCachedLyrics: async (track: TrackInfo) => {
    const next = mocks.cached.length > 1 ? mocks.cached.shift()! : mocks.cached[0]
    return next ? next(track) : null
  },
  saveCachedLyrics: async (track: TrackInfo, lines: LyricLine[]) => {
    mocks.saved.push([track.id, lines.map(line => line.text)])
  },
}))
vi.mock('@/modules/lyrics/lyricsRequest', () => ({
  hasWordTimedLyrics: (lines: LyricLine[]) => lines.some(line => line.words.length > 0),
  loadLyricsSingleFlight: (_track: TrackInfo, load: () => Promise<unknown>, mode?: string, settings?: unknown) => {
    mocks.flights.push([mode, settings])
    return load()
  },
}))
vi.mock('@/modules/lyrics/lyricsFetch', () => ({
  fetchAutomaticLyrics: (track: TrackInfo, _source: string | null, preferWordTimed: boolean) => mocks.automatic!(track, preferWordTimed),
  fetchPreferredSourceLyrics: (track: TrackInfo, source: string) => mocks.preferred!(track, source),
  fetchNeteaseRomanization: async () => null,
  fetchWordTimedLyrics: () => mocks.wordTimed!(),
  preferredLyricMatchSource: (_kind: string | null, preference: string) => (preference === 'automatic' ? null : preference),
}))
vi.mock('@/modules/lyrics/biliSubtitleLoader', async () => {
  const { ref } = await import('vue')
  return {
    biliSubtitleRevision: ref(0),
    loadBiliSubtitleLyrics: (track: TrackInfo) => mocks.subtitles!(track),
  }
})

function line(text: string, startMs = 0): LyricLine {
  return { startMs, durationMs: 1000, words: [], text }
}

function lines(...texts: string[]): LyricLine[] {
  return texts.map((text, index) => line(text, index * 1000))
}

function track(id: string, overrides: Partial<TrackInfo> = {}): TrackInfo {
  return { id, title: `title ${id}`, artist: 'artist', album: '', durationMs: 180_000, coverUrl: '', audioUrl: '', ...overrides }
}

describe('currentLyrics store', () => {
  let router: ReturnType<typeof createInvokeRouter>
  let player: PlayerStub
  let settings: SettingsStub
  const touched: TrackInfo[] = []

  const texts = (store: ReturnType<typeof useCurrentLyricsStore>) => store.lines.map(item => item.text)

  function playing(target: TrackInfo) {
    touched.push(target)
    player.currentTrack = target
  }

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    player = reactive<PlayerStub>({
      hasPlaybackSession: true,
      currentTrack: null,
      isLoadingAudio: false,
      loadedPlaybackTrackKey: null,
      durationMs: 0,
      downloadedTrackForPlayback: () => null,
    })
    mocks.player = player
    settings = reactive<SettingsStub>({
      defaultLyricSource: 'automatic', preferWordTimedLyrics: false, biliCcSubtitleEnabled: true, biliCcSubtitleLanguage: '', biliCcSubtitleAiFallback: true,
    })
    mocks.settings = settings
    mocks.cached = []
    mocks.saved = []
    mocks.automatic = async target => ({ lines: lines(`auto ${target.id}`), source: 'netease' })
    mocks.preferred = async () => null
    mocks.subtitles = async () => null
    mocks.wordTimed = async () => ({ lines: [], source: 'amll_ttml' })
    mocks.flights = []
    setActivePinia(createPinia())
  })

  afterEach(() => {
    for (const target of touched.splice(0)) rememberLyricSource(target, null)
  })

  it('does not fetch anything until a view acquires the lyrics', async () => {
    const fetchSpy = vi.fn(mocks.automatic!)
    mocks.automatic = fetchSpy
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    await flushPromises()
    expect(fetchSpy).not.toHaveBeenCalled()

    store.acquire()
    await flushPromises()

    expect(texts(store)).toEqual(['auto netease:1'])
    expect(store.loading).toBe(false)
    expect(mocks.saved).toEqual([['netease:1', ['auto netease:1']]])
    expect(lyricSourceOf(track('netease:1'))).toBe('netease')
  })

  it('keys the automatic request by the word-timed preference so a toggle does not reuse the old one', async () => {
    playing(track('youtube:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()

    settings.preferWordTimedLyrics = true
    await flushPromises()

    expect(mocks.flights.filter(([mode]) => mode === 'baseline')).toEqual([
      ['baseline', { preferWordTimed: false }],
      ['baseline', { preferWordTimed: true }],
    ])
  })

  it('is pending from the moment it is asked, before the cache answers', async () => {
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    expect([store.pending, store.loading]).toEqual([true, false])
    await flushPromises()
    expect([store.pending, texts(store)]).toEqual([false, ['auto netease:1']])

    // 用户自己换上的歌词不用再等
    playing(track('netease:2'))
    await nextTick()
    expect(store.pending).toBe(true)
    store.replace(lines('mine'))
    await flushPromises()
    expect([store.pending, texts(store)]).toEqual([false, ['mine']])
  })

  it('follows the mods that change lyrics while a song plays', async () => {
    const changers = ref('')
    let mark = '!'
    const change = vi.fn(async (_: unknown, source: readonly LyricLine[]) => source.map(item => ({ ...item, text: item.text + mark })))
    setModLyrics({ fetch: async () => null, change, changers: () => changers.value })
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()
    expect(texts(store)).toEqual(['auto netease:1'])
    expect(change).not.toHaveBeenCalled()

    // 歌词取好以后才打开模组
    changers.value = 'a/1/1'
    await flushPromises()
    expect(texts(store)).toEqual(['auto netease:1!'])

    // 改了设置要重新问，答不上来就用原来的
    mark = '?'
    changers.value = 'a/1/2'
    await flushPromises()
    expect(texts(store)).toEqual(['auto netease:1?'])
    change.mockRejectedValueOnce(new Error('broken'))
    changers.value = 'a/1/3'
    await flushPromises()
    expect(texts(store)).toEqual(['auto netease:1'])

    // 还没答完就关掉了，晚到的回答不算
    const late = deferred<LyricLine[]>()
    change.mockReturnValueOnce(late.promise)
    changers.value = 'a/1/4'
    await flushPromises()
    changers.value = ''
    await flushPromises()
    late.resolve(lines('late'))
    await flushPromises()
    expect(texts(store)).toEqual(['auto netease:1'])
    setModLyrics(null)
  })

  it('stays empty without a playback session', async () => {
    player.hasPlaybackSession = false
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()

    store.acquire()
    await flushPromises()

    expect(texts(store)).toEqual([])
    expect(store.loading).toBe(false)
    expect(mocks.saved).toEqual([])
  })

  it('discards lyrics that arrive for a track that is no longer playing', async () => {
    const slow = deferred<Fetched>()
    mocks.automatic = async target => (target.id === 'netease:1' ? slow.promise : { lines: lines('second'), source: 'qq' })
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()

    playing(track('netease:2'))
    await flushPromises()
    slow.resolve({ lines: lines('first'), source: 'netease' })
    await flushPromises()

    expect(texts(store)).toEqual(['second'])
    expect(mocks.saved.map(([id]) => id)).toEqual(['netease:2'])
    expect(lyricSourceOf(track('netease:1'))).toBeNull()
  })

  it('shows cached lyrics first and lets lyrics from the sync payload replace them', async () => {
    const parsed = deferred<unknown>()
    router.on('parse_lrc_content', () => parsed.promise)
    mocks.cached = [() => lines('cached')]
    playing(track('netease:1', { syncPayload: { matchedLyric: '[00:01.00]synced', matchedLyricSource: 'qq' } }))
    const store = useCurrentLyricsStore()

    store.acquire()
    await flushPromises()
    expect(texts(store)).toEqual(['cached'])
    expect(store.loading).toBe(true)

    parsed.resolve([{ start_ms: 1000, duration_ms: 500, text: 'synced', words: [] }])
    await flushPromises()

    expect(router.callsOf('parse_lrc_content')[0].args).toEqual({ content: '[00:01.00]synced' })
    expect(texts(store)).toEqual(['synced'])
    expect(store.lines[0].startMs).toBe(1000)
    expect(store.loading).toBe(false)
    expect(lyricSourceOf(player.currentTrack)).toBe('qq')
  })

  it('aligns stored secondary tracks before credit lines are removed from the original', async () => {
    const promotion = '酷狗音乐 就是歌多'
    // 照后端 parse_lrc_content 的行为：带歌名歌手时会把宣传语之类的署名行清洗掉
    router.on('parse_lrc_content', (args?: Record<string, unknown>) => String(args?.content ?? '')
      .split('\n')
      .map(row => /^\[(\d+):(\d+)\.(\d+)\](.*)$/.exec(row)!)
      .map(([, minutes, seconds, hundredths, text]) => ({
        start_ms: Number(minutes) * 60_000 + Number(seconds) * 1000 + Number(hundredths) * 10,
        duration_ms: 2000,
        text,
        words: [],
      }))
      .filter(row => !(args?.title && row.text === promotion)))
    playing(track('qq:1', {
      syncPayload: {
        matchedLyric: `[00:00.00]${promotion}\n[00:00.00]你好\n[00:02.00]再见`,
        matchedTranslatedLyric: '[00:00.00]Kugou Music has every song\n[00:00.00]Hello\n[00:02.00]Goodbye',
        matchedRomanizedLyric: '[00:00.00]ku gou yin yue jiu shi ge duo\n[00:00.00]ni hao\n[00:02.00]zai jian',
        matchedLyricSource: 'QQ_MUSIC',
      },
    }))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()

    expect(store.lines.map(item => [item.text, item.translation, item.roman])).toEqual([
      ['你好', 'Hello', 'ni hao'],
      ['再见', 'Goodbye', 'zai jian'],
    ])
  })

  it('keeps lyrics that the user deliberately cleared', async () => {
    const fetchSpy = vi.fn(mocks.automatic!)
    mocks.automatic = fetchSpy
    mocks.cached = [() => lines('cached')]
    playing(track('netease:1', { syncPayload: { matchedLyric: '   ' } }))
    const store = useCurrentLyricsStore()

    store.acquire()
    await flushPromises()

    expect(texts(store)).toEqual([])
    expect(fetchSpy).not.toHaveBeenCalled()
  })

  it('treats a cached local edit as final', async () => {
    const fetchSpy = vi.fn(mocks.automatic!)
    mocks.automatic = fetchSpy
    mocks.cached = [() => lines('my edit')]
    const target = track('netease:1')
    playing(target)
    rememberLyricSource(target, 'local_edit')
    const store = useCurrentLyricsStore()

    store.acquire()
    await flushPromises()

    expect(texts(store)).toEqual(['my edit'])
    expect(fetchSpy).not.toHaveBeenCalled()
  })

  it('prefers the configured lyric source and reloads when that setting changes', async () => {
    mocks.preferred = async (_target, source) => ({ lines: lines(`from ${source}`), source })
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()
    expect(texts(store)).toEqual(['auto netease:1'])

    settings.defaultLyricSource = 'qq'
    await flushPromises()

    expect(texts(store)).toEqual(['from qq'])
    expect(lyricSourceOf(player.currentTrack)).toBe('qq')
  })

  it('uses Bilibili CC subtitles without caching them as music lyrics', async () => {
    mocks.subtitles = async () => ({ lines: lines('作词 : someone', 'subtitle line'), source: 'bilibili_cc' })
    playing(track('bilibili:BV1abc', { source: 'bilibili' }))
    const store = useCurrentLyricsStore()

    store.acquire()
    await flushPromises()

    expect(store.subtitle).not.toBeNull()
    // 字幕原样显示，不做作词作曲行过滤
    expect(texts(store)).toEqual(['作词 : someone', 'subtitle line'])
    expect(mocks.saved).toEqual([])
  })

  it('hides credit lines from music lyrics', async () => {
    mocks.automatic = async () => ({ lines: lines('作词 : someone', 'real line'), source: 'netease' })
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()

    store.acquire()
    await flushPromises()

    expect(texts(store)).toEqual(['real line'])
  })

  it('falls back to whatever the cache holds when fetching fails', async () => {
    mocks.cached = [() => null, () => lines('saved by another window')]
    mocks.automatic = async () => { throw new Error('network down') }
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()

    store.acquire()
    await flushPromises()

    expect(texts(store)).toEqual(['saved by another window'])
    expect(store.loading).toBe(false)
  })

  it('shows cached server lyrics first and then checks the server for changes', async () => {
    const song = track('subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD')
    rememberLyricSource(song, 'subsonic')
    mocks.cached = [() => lines('old copy')]
    const pending = deferred<Fetched>()
    mocks.automatic = () => pending.promise
    playing(song)
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()
    expect(texts(store)).toEqual(['old copy'])

    pending.resolve({ lines: lines('edited on the server'), source: 'subsonic' })
    await flushPromises()
    expect(texts(store)).toEqual(['edited on the server'])
  })

  it('reads the lyrics saved with a downloaded server song while the server is unreachable', async () => {
    const song = track('subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', { audioUrl: '' })
    player.downloadedTrackForPlayback = () => ({ filePath: '/dl/song.flac' })
    router.on('load_local_lyrics', () => [{ start_ms: 0, duration_ms: 1000, text: 'saved with the download', words: [] }])
    mocks.automatic = async () => { throw new Error('API error: subsonic:network') }
    playing(song)
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()

    expect(texts(store)).toEqual(['saved with the download'])
    expect(router.callsOf('load_local_lyrics')[0].args).toEqual({ audioPath: '/dl/song.flac' })

    // 下载删掉后回到服务器的歌词，不能一直停在旧缓存上
    mocks.cached = [() => lines('old copy')]
    mocks.automatic = async () => ({ lines: lines('from the server'), source: 'subsonic' })
    player.downloadedTrackForPlayback = () => null
    player.currentTrack = null
    await flushPromises()
    playing(song)
    await flushPromises()
    expect(texts(store)).toEqual(['from the server'])
  })

  it('keeps cached server lyrics when only an online guess is available', async () => {
    const song = track('subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD')
    rememberLyricSource(song, 'subsonic')
    mocks.cached = [() => lines('from the server')]
    mocks.automatic = async () => ({ lines: lines('a guess'), source: 'lrclib' })
    playing(song)
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()

    expect(texts(store)).toEqual(['from the server'])
    expect(lyricSourceOf(song)).toBe('subsonic')
    expect(mocks.saved).toEqual([])
  })

  it('asks the server again when the cache only holds an online match', async () => {
    const song = track('subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD')
    rememberLyricSource(song, 'lrclib')
    mocks.cached = [() => lines('matched while offline')]
    mocks.automatic = async () => ({ lines: lines('another match'), source: 'lrclib' })
    playing(song)
    const store = useCurrentLyricsStore()
    const release = store.acquire()
    await flushPromises()
    // 服务器仍然没有歌词：留着原来那份，也照样请用户核对
    expect(texts(store)).toEqual(['matched while offline'])
    expect(store.autoMatched).toBe(true)
    release()

    const reload = async (automatic: () => Promise<Fetched>) => {
      mocks.cached = [() => lines('matched while offline')]
      mocks.automatic = automatic
      player.currentTrack = null
      await flushPromises()
      playing(song)
      const done = store.acquire()
      await flushPromises()
      return done
    }
    // 完全断网时没有任何回答，结果也一样
    const releaseOffline = await reload(async () => { throw new Error('API error: subsonic:network') })
    expect(texts(store)).toEqual(['matched while offline'])
    expect(store.autoMatched).toBe(true)
    releaseOffline()

    await reload(async () => ({ lines: lines('from the server'), source: 'subsonic' }))
    expect(texts(store)).toEqual(['from the server'])
    expect(store.autoMatched).toBe(false)
    expect(lyricSourceOf(song)).toBe('subsonic')
  })

  it('marks only automatically searched lyrics for the user to confirm', async () => {
    playing(track('bilibili:BV1', { source: 'bilibili', title: '【洛天依】《夜航星》翻唱' }))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()
    expect(texts(store)).toEqual(['auto bilibili:BV1'])
    expect(store.autoMatched).toBe(true)

    // 用户匹配或编辑换上的歌词不再询问
    store.replace(lines('picked'))
    expect(store.autoMatched).toBe(false)

    // 字幕、同步载荷里的歌词都不是猜出来的
    mocks.subtitles = async () => ({ lines: lines('subtitle'), source: 'bilibili_cc' })
    playing(track('bilibili:BV2', { source: 'bilibili' }))
    await flushPromises()
    expect(texts(store)).toEqual(['subtitle'])
    expect(store.autoMatched).toBe(false)

    router.on('parse_lrc_content', () => [{ start_ms: 0, duration_ms: 500, text: 'synced', words: [] }])
    playing(track('bilibili:BV3', { source: 'bilibili', syncPayload: { matchedLyric: '[00:00.00]synced' } }))
    await flushPromises()
    expect(texts(store)).toEqual(['synced'])
    expect(store.autoMatched).toBe(false)

    // 之前自动搜到并缓存的歌词同样需要核对
    mocks.subtitles = async () => null
    mocks.cached = [() => lines('cached auto')]
    playing(track('bilibili:BV4', { source: 'bilibili' }))
    await flushPromises()
    expect(texts(store)).toEqual(['cached auto'])
    expect(store.autoMatched).toBe(true)
  })

  it('publishes the search title together with the lyrics and not from a superseded request', async () => {
    const lineTimed = deferred<Fetched>()
    mocks.automatic = async (_target, preferWordTimed) => (preferWordTimed
      ? { lines: lines('amll'), source: 'amll_ttml', searchTitle: '夜航星' }
      : lineTimed.promise)
    playing(track('bilibili:BV-title', { source: 'bilibili', title: '【洛天依】《夜航星》PV' }))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()

    // 关着逐词偏好的请求还在路上时打开偏好，新请求先拿到按书名号歌名搜到的歌词
    settings.preferWordTimedLyrics = true
    await flushPromises()
    expect(texts(store)).toEqual(['amll'])
    expect(autoSearchTitleOf('bilibili:BV-title')).toBe('夜航星')

    lineTimed.resolve({ lines: lines('line timed'), source: 'netease', searchTitle: null })
    await flushPromises()
    expect(texts(store)).toEqual(['amll'])
    expect(autoSearchTitleOf('bilibili:BV-title')).toBe('夜航星')
  })

  it('does not ask about sidecar files or YouTube lyrics found by fetch_lyrics', async () => {
    mocks.automatic = async () => ({ lines: lines('sidecar'), source: 'local' })
    playing(track('local:1', { title: '《夜航星》 live' }))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()
    expect(texts(store)).toEqual(['sidecar'])
    expect(store.autoMatched).toBe(false)

    mocks.automatic = async () => ({ lines: lines('from video'), source: 'youtube' })
    playing(track('youtube:abc', { title: '《夜航星》 MV' }))
    await flushPromises()
    expect(texts(store)).toEqual(['from video'])
    expect(store.autoMatched).toBe(false)

    // 缓存下来的 YouTube 歌词同样不问；真实缓存读出时会记下来源
    mocks.cached = [(target) => { rememberLyricSource(target, 'youtube'); return lines('cached video') }]
    playing(track('youtube:def', { title: '《夜航星》 MV' }))
    await flushPromises()
    expect(texts(store)).toEqual(['cached video'])
    expect(store.autoMatched).toBe(false)
  })

  it('lets an edit replace lyrics that are still loading', async () => {
    const slow = deferred<Fetched>()
    mocks.automatic = () => slow.promise
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()

    store.replace(lines('edited'))
    expect(store.loading).toBe(false)
    slow.resolve({ lines: lines('fetched'), source: 'netease' })
    await flushPromises()

    expect(texts(store)).toEqual(['edited'])
    expect(mocks.saved).toEqual([])
  })

  it('stops fetching after the last view releases, and catches up on the next acquire', async () => {
    const fetchSpy = vi.fn(mocks.automatic!)
    mocks.automatic = fetchSpy
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    const releaseA = store.acquire()
    const releaseB = store.acquire()
    await flushPromises()
    expect(fetchSpy).toHaveBeenCalledTimes(1)

    releaseA()
    releaseA()
    playing(track('netease:2'))
    await flushPromises()
    expect(fetchSpy).toHaveBeenCalledTimes(2)

    releaseB()
    playing(track('netease:3'))
    await flushPromises()
    expect(fetchSpy).toHaveBeenCalledTimes(2)
    expect(texts(store)).toEqual([])

    store.acquire()
    await flushPromises()
    expect(fetchSpy).toHaveBeenCalledTimes(3)
    expect(texts(store)).toEqual(['auto netease:3'])
  })

  it('lays word times over the lyrics they were made for, and never caches them', async () => {
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    expect(store.inUse).toBe(false)
    const release = store.acquire()
    expect(store.inUse).toBe(true)
    await flushPromises()

    const source = store.sourceLines
    store.applyWordTimes(source, lines('timed'))
    expect(texts(store)).toEqual(['timed'])
    expect(store.sourceLines).toBe(source)
    // 起播后才补上的时长不算换了歌词
    player.currentTrack = { ...player.currentTrack!, durationMs: 200_000 }
    await flushPromises()
    expect(store.sourceLines).toBe(source)
    expect(texts(store)).toEqual(['timed'])

    store.applyWordTimes(source, null)
    expect(texts(store)).toEqual(['auto netease:1'])
    store.applyWordTimes(source, lines('timed'))
    playing(track('netease:2'))
    await flushPromises()
    expect(texts(store)).toEqual(['auto netease:2'])
    expect(mocks.saved.map(([, saved]) => saved)).toEqual([['auto netease:1'], ['auto netease:2']])
    release()
    expect(store.inUse).toBe(false)
  })

  it('says while word timing is still on its way, for the current song only', async () => {
    settings.preferWordTimedLyrics = true
    const first = deferred<{ lines: LyricLine[]; source: string }>()
    const second = deferred<{ lines: LyricLine[]; source: string }>()
    const answers = [first, second]
    mocks.wordTimed = () => answers.shift()!.promise
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()
    expect([store.pending, store.improving]).toEqual([false, true])

    playing(track('netease:2'))
    await flushPromises()
    first.resolve({ lines: [], source: 'amll_ttml' })
    await flushPromises()
    expect(store.improving).toBe(true)

    second.resolve({ lines: [{ ...line('auto netease:2'), words: [{ startMs: 0, durationMs: 500, text: 'auto netease:2' }] }], source: 'amll_ttml' })
    await flushPromises()
    expect(store.improving).toBe(false)
    expect(store.lines[0].words).toHaveLength(1)
  })

  it('stops waiting for improvements when they fail or the lyrics are edited', async () => {
    settings.preferWordTimedLyrics = true
    const answers = [deferred<{ lines: LyricLine[]; source: string }>(), deferred<{ lines: LyricLine[]; source: string }>()]
    const [failing, abandoned] = answers
    mocks.wordTimed = () => answers.shift()!.promise
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()
    failing.reject(new Error('offline'))
    await flushPromises()
    expect(store.improving).toBe(false)

    playing(track('netease:2'))
    await flushPromises()
    expect(store.improving).toBe(true)
    store.replace(lines('edited'))
    expect(store.improving).toBe(false)
    abandoned.resolve({ lines: [], source: 'amll_ttml' })
    await flushPromises()
    expect(store.improving).toBe(false)
  })

  it('waits for a mod that is still changing the lyrics', async () => {
    const answer = deferred<LyricLine[] | null>()
    setModLyrics({ fetch: async () => null, change: () => answer.promise, changers: () => 'mod@1' })
    playing(track('netease:1'))
    const store = useCurrentLyricsStore()
    store.acquire()
    await flushPromises()
    expect(store.improving).toBe(true)
    answer.resolve(lines('changed'))
    await flushPromises()
    setModLyrics(null)
    expect([store.improving, texts(store)]).toEqual([false, ['changed']])
  })
})
