import { computed, watch } from 'vue'
import { publishLyrics, type PublishedLyrics } from '@/modules/lyricsApi/client'
import { serializeLyrics } from '@/modules/lyricsApi/serialize'
import { describeLyricSource } from '@/modules/lyricsApi/source'
import { trackPartId } from '@/modules/lyrics/lyricOffsetKey'
import { lyricSourceOf } from '@/modules/lyrics/lyricSource'
import { useCurrentLyricsStore } from '@/stores/currentLyrics'
import { useLyricOffsetStore } from '@/stores/lyricOffset'
import { usePlayerStore } from '@/stores/player'
import { useSettingsStore } from '@/stores/settings'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const log = createLogger('lyrics-api')

/** 开启本地歌词接口时把当前歌词交给后端；曲目和进度由后端自己取，页面释放后仍然准确 */
export function installLyricsApi(): () => void {
  const player = usePlayerStore()
  const settings = useSettingsStore()
  const lyrics = useCurrentLyricsStore()
  const offsets = useLyricOffsetStore()
  // 只改偏移时不用重写整首歌词
  const spl = computed(() => serializeLyrics(lyrics.lines))
  let queued: PublishedLyrics | null = null
  let sending = false
  let lastSent = ''

  function current(): PublishedLyrics | null {
    const track = player.hasPlaybackSession ? player.currentTrack : null
    if (!track) return null
    const text = spl.value
    const userOffsetMs = offsets.getUserOffsetMs(track)
    return {
      // 与推给系统媒体会话的标识一致，后端靠它把歌词配到正在放的那首
      trackId: trackPartId(track),
      state: text ? 'ready' : lyrics.pending ? 'loading' : 'unavailable',
      ...describeLyricSource(text ? lyricSourceOf(track) : null),
      spl: text,
      // 应用内正值是提前，接口约定正值是延后；减法不会产生 -0
      trackOffsetMs: 0 - userOffsetMs,
      sourceOffsetMs: userOffsetMs - offsets.effectiveOffsetMs(track),
    }
  }

  /** 逐条按顺序发，来不及发的只留最新一份，旧歌词不会后到 */
  async function send(next: PublishedLyrics) {
    queued = next
    if (sending) return
    sending = true
    while (queued) {
      const lyric = queued
      queued = null
      const key = JSON.stringify(lyric)
      if (key === lastSent) continue
      try {
        await publishLyrics(lyric)
        lastSent = key
      } catch (error) {
        log.warn('lyrics not published:', summarizeLogError(error))
      }
    }
    sending = false
  }

  return watch(() => settings.localLyricsApiEnabled, (enabled, _, onCleanup) => {
    if (!enabled) return
    const release = lyrics.acquire()
    // 换歌时曲目、歌词、来源先后变化，等这一轮都更新完再取
    const stop = watch(current, next => { if (next) void send(next) }, { immediate: true, flush: 'post' })
    onCleanup(() => {
      stop()
      release()
    })
  }, { immediate: true })
}
