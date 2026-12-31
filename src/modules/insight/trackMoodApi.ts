// 音乐情绪的后端命令
import { invoke } from '@tauri-apps/api/core'
import { toBackendTrack } from '@/modules/lyrics/syncTrackPayload'
import type { TrackInfo } from '@/types/track'
import type { InsightSource, MusicMood, TrackMood } from './musicMood'

/** 没有结论的歌不在返回结果里 */
export function fetchTrackMoods(identityKeys: string[], source: InsightSource) {
  return invoke<Record<string, TrackMood>>('get_track_moods', { identityKeys, source })
}

/** 一首歌的节拍、情绪和标签，交给模组用。`energy` 0 沉静 1 亢奋，`brightness` 0 低落 1 明快 */
export interface SongAnalysis {
  bpm: number | null
  moods: { name: MusicMood, share: number, energy: number, brightness: number }[]
  tags: string[]
}

export function fetchSongAnalysis(track: TrackInfo, source: InsightSource) {
  return invoke<SongAnalysis | null>('get_song_analysis', { track: toBackendTrack(track), source })
}

/** 向网易云询问标签，新增内容或清空旧结论时通知统计页刷新 */
export function lookupTrackMood(track: TrackInfo) {
  return invoke<boolean>('lookup_track_mood', { track: toBackendTrack(track) })
}

/** 分析这一代际正在播放的音频，在线歌曲等整首缓存完成，返回是否需要刷新统计 */
export function analyzeTrackMood(track: TrackInfo, lyrics: string[], requestGeneration: number) {
  return invoke<boolean>('analyze_track_mood', { track: toBackendTrack(track), lyrics, requestGeneration })
}

/** 停下等待中和分析到一半的歌 */
export function stopMoodAnalysis() {
  return invoke('stop_mood_analysis')
}

export interface MoodBackfillBatch {
  asked: number
  updated: number
  remaining: number
  failedKeys: string[]
}

export function backfillTrackMoods(identityKeys: string[], limit: number) {
  return invoke<MoodBackfillBatch>('backfill_track_moods', { identityKeys, limit })
}
