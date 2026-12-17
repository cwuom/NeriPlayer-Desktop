// 按情绪汇总收听时长（对齐 Android summarizeMoodListening）
import { MUSIC_MOODS, type MusicMood, type TrackMood } from './musicMood'

interface ListenedTrack {
  identityKey: string
  totalListenMs: number
}

export interface MoodListening<T> {
  mood: MusicMood
  /** 以已识别情绪的收听时长为分母，各情绪之和为 1 */
  share: number
  /** 这种情绪占比最高的歌；收听时长是整首的，不按情绪拆分 */
  tracks: T[]
}

export interface TagListening {
  tag: string
  listenMs: number
  trackCount: number
}

export interface MoodListeningInsights<T> {
  moods: MoodListening<T>[]
  tags: TagListening[]
  /** 时段内已识别出情绪的歌曲数 */
  analyzedTracks: number
}

/** 一首歌有多种情绪时按占比拆分时长，各情绪之和等于总时长，不会重复计算 */
export function summarizeMoodListening<T extends ListenedTrack>(
  items: readonly T[],
  moods: Readonly<Record<string, TrackMood>>,
  trackLimit: number,
): MoodListeningInsights<T> {
  const perMood = new Map<MusicMood, Array<{ track: T, listenMs: number }>>()
  const perTag = new Map<string, TagListening>()
  let analyzedTracks = 0
  for (const track of items) {
    const found = moods[track.identityKey]
    if (!found) continue
    const listenMs = Math.max(0, track.totalListenMs)
    if (found.moods.length) analyzedTracks++
    for (const { mood, weight } of found.moods) {
      const entry = { track, listenMs: listenMs * weight }
      const known = perMood.get(mood)
      if (known) known.push(entry)
      else perMood.set(mood, [entry])
    }
    for (const tag of found.tags) {
      const known = perTag.get(tag) ?? { tag, listenMs: 0, trackCount: 0 }
      known.listenMs += listenMs
      known.trackCount++
      perTag.set(tag, known)
    }
  }
  const sums = [...perMood].map(([mood, entries]) => ({
    mood,
    entries,
    sum: entries.reduce((sum, entry) => sum + entry.listenMs, 0),
  }))
  const total = sums.reduce((sum, entry) => sum + entry.sum, 0)
  return {
    moods: sums
      .filter(entry => entry.sum > 0)
      .map(({ mood, entries, sum }) => ({
        mood,
        share: sum / total,
        tracks: entries.sort((a, b) => b.listenMs - a.listenMs).slice(0, trackLimit).map(entry => entry.track),
      }))
      .sort((a, b) => b.share - a.share || MUSIC_MOODS.indexOf(a.mood) - MUSIC_MOODS.indexOf(b.mood)),
    tags: [...perTag.values()].sort((a, b) => b.listenMs - a.listenMs || (a.tag < b.tag ? -1 : 1)),
    analyzedTracks,
  }
}

/** 占比不到这么多的情绪才并进「其他」，光谱上也窄得看不清 */
const MIN_LISTED_SHARE = 0.01

/** 按占比从高到低的情绪里，单独列出前多少种；只剩一种时不必为它单开「其他」 */
export function listedMoodCount(moods: ReadonlyArray<{ share: number }>): number {
  const listed = moods.filter(entry => entry.share >= MIN_LISTED_SHARE).length
  return moods.length - listed <= 1 ? moods.length : listed
}
