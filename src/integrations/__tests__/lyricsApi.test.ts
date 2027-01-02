import { nextTick, reactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { installLyricsApi } from '@/integrations/lyricsApi'
import type { PublishedLyrics } from '@/modules/lyricsApi/client'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ warn: vi.fn() }) }))

const release = vi.fn()
const settings = reactive({ localLyricsApiEnabled: true })
const player = reactive({ hasPlaybackSession: true, currentTrack: null as { id: string, album?: string } | null })
const lyrics = reactive({ lines: [] as object[], pending: false, acquire: vi.fn(() => release) })
const offset = reactive({ user: 0, effective: 0 })
const source = reactive({ value: null as string | null })
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => settings }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
vi.mock('@/stores/currentLyrics', () => ({ useCurrentLyricsStore: () => lyrics }))
vi.mock('@/stores/lyricOffset', () => ({
  useLyricOffsetStore: () => ({ getUserOffsetMs: () => offset.user, effectiveOffsetMs: () => offset.effective }),
}))
vi.mock('@/modules/lyrics/lyricSource', () => ({ lyricSourceOf: () => source.value }))

const published = () => invoke.mock.calls.map(call => (call[1] as { lyrics: PublishedLyrics }).lyrics)
const line = (text: string) => ({ startMs: 1_000, durationMs: 0, words: [], text })

async function settle() {
  for (let i = 0; i < 5; i++) await nextTick()
}

describe('publishing lyrics for other apps', () => {
  let stop: () => void

  beforeEach(() => {
    vi.clearAllMocks()
    invoke.mockResolvedValue(undefined)
    settings.localLyricsApiEnabled = true
    Object.assign(player, { hasPlaybackSession: true, currentTrack: { id: 'netease:1' } })
    Object.assign(lyrics, { lines: [line('一')], pending: false })
    Object.assign(offset, { user: 200, effective: 1_200 })
    source.value = 'CLOUD_MUSIC'
  })
  afterEach(() => stop())

  it('sends the lyrics with the offset sign other apps expect', async () => {
    stop = installLyricsApi()
    await settle()
    expect(published()).toEqual([{
      trackId: 'netease:1', state: 'ready', source: 'netease', sourceName: 'NetEase Cloud Music',
      spl: '[00:01.000]一', trackOffsetMs: -200, sourceOffsetMs: -1_000,
    }])
  })

  it('names the part of a video the way the media session does', async () => {
    player.currentTrack = { id: 'bilibili:170001', album: 'Bilibili|11|BV1' }
    stop = installLyricsApi()
    await settle()
    expect(published().map(({ trackId }) => trackId)).toEqual(['bilibili:170001:11'])
  })

  it('says when lyrics are loading and when there are none', async () => {
    Object.assign(lyrics, { lines: [], pending: true })
    stop = installLyricsApi()
    await settle()
    lyrics.pending = false
    await settle()
    expect(published().map(({ state, spl, source: from }) => [state, spl, from])).toEqual([['loading', '', ''], ['unavailable', '', '']])
  })

  it('does not fetch or send anything while turned off', async () => {
    settings.localLyricsApiEnabled = false
    stop = installLyricsApi()
    await settle()
    expect(lyrics.acquire).not.toHaveBeenCalled()
    expect(invoke).not.toHaveBeenCalled()

    settings.localLyricsApiEnabled = true
    await settle()
    expect(published()).toHaveLength(1)
    settings.localLyricsApiEnabled = false
    await settle()
    expect(release).toHaveBeenCalledTimes(1)
    lyrics.lines = [line('二')]
    await settle()
    expect(invoke).toHaveBeenCalledTimes(1)
  })

  it('sends only the newest lyrics after a slow delivery', async () => {
    let finish = () => {}
    invoke.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve }))
    stop = installLyricsApi()
    for (const text of ['二', '三']) {
      lyrics.lines = [line(text)]
      await settle()
    }
    expect(invoke).toHaveBeenCalledTimes(1)
    finish()
    await settle()
    expect(published().map(({ spl }) => spl)).toEqual(['[00:01.000]一', '[00:01.000]三'])
  })

  it('repeats nothing that did not change, but retries after a failure', async () => {
    invoke.mockRejectedValueOnce(new Error('offline'))
    stop = installLyricsApi()
    await settle()
    player.currentTrack = { id: 'netease:1' }
    await settle()
    expect(invoke).toHaveBeenCalledTimes(2)
    player.currentTrack = { id: 'netease:1' }
    await settle()
    expect(invoke).toHaveBeenCalledTimes(2)
  })

  it('has nothing to say without a playback session', async () => {
    player.hasPlaybackSession = false
    stop = installLyricsApi()
    await settle()
    expect(invoke).not.toHaveBeenCalled()
  })
})
