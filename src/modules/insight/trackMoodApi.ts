// 音乐情绪的后端命令
import { invoke } from '@tauri-apps/api/core'
import { toBackendTrack } from '@/modules/lyrics/syncTrackPayload'
import type { TrackInfo } from '@/types/track'
import type { InsightSource, TrackMood } from './musicMood'

/** 没有结论的歌不在返回结果里 */
export function fetchTrackMoods(identityKeys: string[], source: InsightSource) {
  return invoke<Record<string, TrackMood>>('get_track_moods', { identityKeys, source })
}

/** 向网易云询问这首歌的标签；返回是否得到了新内容 */
export function lookupTrackMood(track: TrackInfo) {
  return invoke<boolean>('lookup_track_mood', { track: toBackendTrack(track) })
}

/** 分析这一代际正在播放的音频，在线歌曲会等到整首缓存完成；返回是否得到了新内容，已经换歌时为否 */
export function analyzeTrackMood(track: TrackInfo, lyrics: string[], requestGeneration: number) {
  return invoke<boolean>('analyze_track_mood', { track: toBackendTrack(track), lyrics, requestGeneration })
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
