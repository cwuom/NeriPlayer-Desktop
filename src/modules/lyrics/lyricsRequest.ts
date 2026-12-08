import type { LyricLine, TrackInfo } from '@/types/track'

const inFlightLyrics = new Map<string, Promise<unknown>>()

export function lyricsIdentity(track: TrackInfo): string {
  if (track.id) return track.id
  return `${track.title.trim()}::${track.artist.trim()}::${track.durationMs || 0}`
}

/** 会改变取词结果的设置，写进在途请求的键 */
export type LyricsRequestSettings = Readonly<Record<string, string | number | boolean>>

function requestKey(track: TrackInfo, mode: 'baseline' | 'word-timed', settings?: LyricsRequestSettings): string {
  if (mode === 'word-timed') {
    return JSON.stringify([mode, lyricsIdentity(track), track.title, track.artist, track.durationMs])
  }
  return settings ? JSON.stringify([lyricsIdentity(track), settings]) : lyricsIdentity(track)
}

/// 同一首歌同时只发一个请求；正在播放页与桌面歌词共用，因此同一 mode、同一 settings 的 loader 必须返回同一种结果。
/// 结果随设置变化时（自动取词随逐词偏好变）传 settings：设置不同的在途请求各发各的，相同的照常合并
export function loadLyricsSingleFlight<T>(
  track: TrackInfo,
  loader: () => Promise<T>,
  mode: 'baseline' | 'word-timed' = 'baseline',
  settings?: LyricsRequestSettings,
): Promise<T> {
  const key = requestKey(track, mode, settings)
  const current = inFlightLyrics.get(key)
  if (current) return current as Promise<T>

  let request: Promise<T>
  try {
    request = Promise.resolve(loader())
  } catch (error) {
    request = Promise.reject(error)
  }
  inFlightLyrics.set(key, request)
  const release = () => {
    if (inFlightLyrics.get(key) === request) {
      inFlightLyrics.delete(key)
    }
  }
  request.then(release, release)
  return request
}

export function hasWordTimedLyrics(lines: readonly LyricLine[]): boolean {
  return lines.some(line => line.words.some(word => word.text.trim() && word.durationMs > 0))
}

export function hasLyricsRequestInFlight(track: TrackInfo): boolean {
  return inFlightLyrics.has(lyricsIdentity(track))
}
