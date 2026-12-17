import { nextTick, reactive } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { STEADY_PLAYBACK_MS } from '@/modules/insight/steadyPlayback'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import { installTrackMoodRecognition } from '../trackMood'

const songA = { id: 'a', source: 'netease', playlistKey: 'p' }
const songB = { id: 'b', source: 'netease', playlistKey: 'p' }
const recognize = vi.fn()
const player = reactive({
  currentTrack: songA,
  isPlaying: true,
  isLoadingAudio: false,
  hasPlaybackSession: true,
  loadedPlaybackTrackKey: loadedPlaybackTrackKey(songA),
  loadedPlaybackGeneration: () => 5,
})

vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => ({ trackMoodEnabled: true }) }))
vi.mock('@/stores/currentLyrics', () => ({ useCurrentLyricsStore: () => ({ loading: false, lines: [] }) }))
vi.mock('@/stores/trackMoods', () => ({ useTrackMoodsStore: () => ({ recognize }) }))
vi.mock('@/modules/lyrics/lyricsCache', () => ({ readCachedLyrics: async () => null }))

describe('installTrackMoodRecognition', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers() })

  it('recognises only the song the engine has loaded, with its generation', async () => {
    const stop = installTrackMoodRecognition()
    vi.advanceTimersByTime(STEADY_PLAYBACK_MS)
    expect(recognize).toHaveBeenCalledExactlyOnceWith(songA, 5, expect.any(Function))

    // 删掉正在播放的 A：队列选中 B，引擎里仍是 A
    player.currentTrack = songB
    await nextTick()
    vi.advanceTimersByTime(STEADY_PLAYBACK_MS)
    expect(recognize).toHaveBeenCalledTimes(1)

    player.loadedPlaybackTrackKey = loadedPlaybackTrackKey(songB)
    await nextTick()
    vi.advanceTimersByTime(STEADY_PLAYBACK_MS)
    expect(recognize).toHaveBeenLastCalledWith(songB, 5, expect.any(Function))
    stop()
  })
})
