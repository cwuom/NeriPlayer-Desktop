import { beforeEach, describe, expect, it, vi } from 'vitest'

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

const { fetchAutomaticLyrics, fetchQqSongLyrics } = await import('@/modules/lyrics/lyricsFetch')
const { autoSearchTitleOf } = await import('@/modules/lyrics/autoLyricConfirm')

const lineLevel = { source: 'lrclib', lines: [{ start_ms: 0, duration_ms: 3000, text: '歌词' }] }
const wordTimed = {
  source: 'amll_ttml',
  lines: [{ start_ms: 0, duration_ms: 3000, text: '歌词', words: [{ start_ms: 0, duration_ms: 1500, text: '歌' }] }],
}
const empty = { source: null, lines: [] }

const biliTrack = { id: 'bilibili:BV1', title: '【洛天依】《歌名》原创PV', artist: 'UP', durationMs: 200_000 }

const LYRIC_COMMANDS = new Set(['fetch_lyrics', 'fetch_word_timed_lyrics', 'fetch_qq_song_lyrics', 'fetch_subsonic_lyrics'])

// 其它模块（如日志转发）也会调用 invoke，这里只模拟并断言取词命令
function respond(handlers: Record<string, (args: Record<string, unknown>) => unknown>) {
  invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
    if (!LYRIC_COMMANDS.has(command)) return undefined
    const handler = handlers[command]
    if (!handler) throw new Error(`unexpected command ${command}`)
    return handler(args)
  })
}

function lyricCalls(): Array<[string, Record<string, unknown>]> {
  return invoke.mock.calls.filter(([command]) => LYRIC_COMMANDS.has(command)) as Array<[string, Record<string, unknown>]>
}

describe('fetchAutomaticLyrics', () => {
  beforeEach(() => invoke.mockReset())

  it('uses word-timed lyrics first for Bilibili playback when preferred', async () => {
    respond({ fetch_word_timed_lyrics: () => wordTimed, fetch_lyrics: () => lineLevel })

    const result = await fetchAutomaticLyrics(biliTrack, 'bilibili', true)

    expect(result.source).toBe('amll_ttml')
    expect(lyricCalls()).toEqual([['fetch_word_timed_lyrics', { title: '歌名', artist: 'UP', durationMs: 200_000 }]])
  })

  it('falls back to the lyric waterfall when word-timed lookup has no word timing or fails', async () => {
    respond({ fetch_word_timed_lyrics: () => lineLevel, fetch_lyrics: () => lineLevel })
    expect((await fetchAutomaticLyrics(biliTrack, 'bilibili', true)).source).toBe('lrclib')

    invoke.mockReset()
    respond({ fetch_word_timed_lyrics: () => { throw new Error('offline') }, fetch_lyrics: () => lineLevel })
    expect((await fetchAutomaticLyrics(biliTrack, 'bilibili', true)).source).toBe('lrclib')
  })

  it('skips the word-timed lookup when not preferred or not Bilibili', async () => {
    respond({ fetch_lyrics: () => lineLevel })

    await fetchAutomaticLyrics(biliTrack, 'bilibili', false)
    await fetchAutomaticLyrics(biliTrack, 'youtube', true)

    expect(lyricCalls().map(([command]) => command)).toEqual(['fetch_lyrics', 'fetch_lyrics'])
  })

  it('forwards the album and word-timed preference for YouTube auto matching', async () => {
    const calls: Array<Record<string, unknown>> = []
    respond({ fetch_lyrics: (args) => { calls.push(args); return lineLevel } })

    const track = { id: 'youtube:v1', title: 'Lemon', artist: '米津玄師', album: 'STRAY SHEEP', durationMs: 255_000 }
    await fetchAutomaticLyrics(track, 'youtube', false)
    await fetchAutomaticLyrics(track, 'youtube', true)

    expect(calls.map(({ youtubeVideoId, album, preferWordTimed }) => ({ youtubeVideoId, album, preferWordTimed }))).toEqual([
      { youtubeVideoId: 'v1', album: 'STRAY SHEEP', preferWordTimed: false },
      { youtubeVideoId: 'v1', album: 'STRAY SHEEP', preferWordTimed: true },
    ])
  })

  it('tries the quoted song title before the full video title', async () => {
    const titles: unknown[] = []
    respond({ fetch_lyrics: (args) => { titles.push(args.title); return args.title === biliTrack.title ? lineLevel : empty } })

    const result = await fetchAutomaticLyrics(biliTrack, 'bilibili', false)

    expect(titles).toEqual(['歌名', biliTrack.title])
    expect(result.source).toBe('lrclib')
    // 按原标题搜到的不是猜的，不请用户核对
    expect(result.searchTitle).toBeNull()
  })

  it('reports the quoted song title only when it actually found the lyrics', async () => {
    respond({ fetch_lyrics: () => lineLevel })
    expect((await fetchAutomaticLyrics(biliTrack, 'bilibili', false)).searchTitle).toBe('歌名')

    // 旁挂文件或视频自带的歌词与搜索词无关
    invoke.mockReset()
    respond({ fetch_lyrics: () => ({ ...lineLevel, source: 'local' }) })
    expect((await fetchAutomaticLyrics(biliTrack, 'bilibili', false)).searchTitle).toBeNull()

    invoke.mockReset()
    respond({ fetch_lyrics: () => empty })
    expect((await fetchAutomaticLyrics(biliTrack, 'bilibili', false)).searchTitle).toBeNull()
  })

  it('leaves publishing the search title to the caller that checked the result is still current', async () => {
    respond({ fetch_lyrics: () => lineLevel })
    await fetchAutomaticLyrics({ ...biliTrack, id: 'bilibili:BV-unpublished' }, 'bilibili', false)
    expect(autoSearchTitleOf('bilibili:BV-unpublished')).toBeNull()
  })

  it('asks the music server for its own lyrics and leaves matching to the backend', async () => {
    respond({ fetch_subsonic_lyrics: () => ({ ...lineLevel, source: 'subsonic' }) })
    const track = { id: 'subsonic:v1:11111111-1111-4111-8111-111111111111:QWJD', title: '《歌名》', artist: 'A', durationMs: 1234.6 }

    const result = await fetchAutomaticLyrics(track, 'subsonic', true)

    expect(result).toMatchObject({ source: 'subsonic', searchTitle: null })
    expect(lyricCalls()).toEqual([['fetch_subsonic_lyrics', {
      trackId: track.id, title: '《歌名》', artist: 'A', album: null, durationMs: 1235, preferWordTimed: true,
    }]])
  })

  it('keeps the platform title for tracks fetched by NetEase id', async () => {
    const titles: unknown[] = []
    respond({ fetch_lyrics: (args) => { titles.push(args.title); return empty } })

    const result = await fetchAutomaticLyrics({ id: 'netease:1', title: '《歌名》', artist: 'A' }, 'netease', false)

    expect(titles).toEqual(['《歌名》'])
    expect(result).toEqual({ source: null, lines: [], searchTitle: null })
  })
})

describe('fetchQqSongLyrics', () => {
  beforeEach(() => invoke.mockReset())

  const args = { songMid: 'mid', title: '歌名', artist: 'A', durationMs: 200_000, preferWordTimed: true }

  it('passes the selected song and maps word-timed lines from the backend', async () => {
    respond({ fetch_qq_song_lyrics: () => ({ lyric: null, translatedLyric: null, wordTimed }) })

    const result = await fetchQqSongLyrics(args)

    expect(lyricCalls()).toEqual([['fetch_qq_song_lyrics', args]])
    expect(result.lyric).toBeNull()
    expect(result.wordTimed.source).toBe('amll_ttml')
    expect(result.wordTimed.lines[0]).toMatchObject({ startMs: 0, durationMs: 3000, text: '歌词' })
  })

  it('keeps the QQ lyric and translation when there is no word timing', async () => {
    respond({
      fetch_qq_song_lyrics: () => ({ lyric: '[00:01.00]原文', translatedLyric: '[00:01.00]翻译', wordTimed: empty }),
    })

    expect(await fetchQqSongLyrics({ ...args, preferWordTimed: false })).toEqual({
      lyric: '[00:01.00]原文', translatedLyric: '[00:01.00]翻译', wordTimed: { source: null, lines: [] },
    })
  })
})
