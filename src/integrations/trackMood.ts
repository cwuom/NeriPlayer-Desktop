// 音乐情绪识别接入：一首歌稳定播放后识别一次，歌词词义用界面或缓存里现成的，不为此联网取词
import { watch } from 'vue'
import { readCachedLyrics } from '@/modules/lyrics/lyricsCache'
import { loadedPlaybackTrackKey } from '@/modules/playback/playbackRequest'
import { watchSteadyPlayback } from '@/modules/insight/steadyPlayback'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { useTrackMoodsStore } from '@/stores/trackMoods'
import type { TrackInfo } from '@/types/track'

const LYRICS_WAIT_MS = 10_000

function whenSettled(busy: () => boolean, timeoutMs: number): Promise<void> {
  if (!busy()) return Promise.resolve()
  return new Promise(resolve => {
    const finish = () => {
      stop()
      clearTimeout(timer)
      resolve()
    }
    const timer = setTimeout(finish, timeoutMs)
    const stop = watch(busy, value => { if (!value) finish() })
  })
}

export async function availableLyricLines(track: TrackInfo): Promise<string[]> {
  const player = usePlayerStore()
  const lyrics = useCurrentLyricsStore()
  await whenSettled(() => player.currentTrack?.id === track.id && lyrics.loading, LYRICS_WAIT_MS)
  const shown = player.currentTrack?.id === track.id ? lyrics.lines : []
  const lines = shown.length ? shown : (await readCachedLyrics(track))?.lines ?? []
  return lines.map(line => line.text).filter(text => text.trim())
}

/** 返回值停止识别；已经开始的那首会做完，用户关掉识别时才中途停下 */
export function installTrackMoodRecognition(): () => void {
  const settings = useSettingsStore()
  const player = usePlayerStore()
  const moods = useTrackMoodsStore()
  return watchSteadyPlayback(
    () => {
      const track = player.currentTrack
      if (!settings.trackMoodEnabled || !track?.id) return null
      // 删掉正在播放的歌后队列会先选中下一首，引擎里放的仍是原来那首
      const loaded = player.hasPlaybackSession && !player.isLoadingAudio
        && player.loadedPlaybackTrackKey === loadedPlaybackTrackKey(track)
      return { key: `${track.source ?? ''}:${track.id}`, track, playing: player.isPlaying && loaded }
    },
    track => void moods.recognize(track, player.loadedPlaybackGeneration(), () => availableLyricLines(track)),
  )
}
