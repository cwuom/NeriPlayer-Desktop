import { defineStore } from 'pinia'
import { ref } from 'vue'
import type { TrackInfo } from '@/types/track'
import { heartbeatKey } from '@/modules/playback/heartbeat'
import { createLogger } from '@/utils/logger'

const log = createLogger('disliked-songs')

const STORAGE_KEY = 'neri:heartbeat-disliked'
/** 对齐 Android DEFAULT_DISLIKED_LIMIT：超出时淘汰最早标记的 */
export const DISLIKED_SONGS_LIMIT = 500

export function decodeDislikedKeys(raw: string | null): string[] {
  if (!raw) return []
  try {
    const parsed: unknown = JSON.parse(raw)
    if (!Array.isArray(parsed)) return []
    const keys = parsed.filter((item): item is string => typeof item === 'string')
      .map(item => item.trim()).filter(Boolean)
    return [...new Set(keys)].slice(-DISLIKED_SONGS_LIMIT)
  } catch (error) {
    log.warn('decode disliked keys failed:', error)
    return []
  }
}

/**
 * 心动模式「不喜欢」的歌。网易云没有对应接口，名单只存在本机，不进同步归档
 * （歌手名单会同步，见 dislikedArtists）；心动推荐命中名单的歌不会进队列
 */
export const useDislikedSongsStore = defineStore('dislikedSongs', () => {
  const keys = ref<string[]>(decodeDislikedKeys(localStorage.getItem(STORAGE_KEY)))

  function persist() {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(keys.value))
    } catch (error) {
      log.warn('persist disliked keys failed:', error)
    }
  }

  function isDisliked(track: Pick<TrackInfo, 'id'> | null | undefined): boolean {
    return !!track && keys.value.includes(heartbeatKey(track))
  }

  /** 切换标记，返回切换后是否处于「不喜欢」 */
  function toggle(track: Pick<TrackInfo, 'id'>): boolean {
    const key = heartbeatKey(track)
    if (keys.value.includes(key)) {
      keys.value = keys.value.filter(item => item !== key)
      persist()
      return false
    }
    // 新标记放末尾，超上限时丢最早的，而不是把刚点的这首丢掉
    keys.value = [...keys.value, key].slice(-DISLIKED_SONGS_LIMIT)
    persist()
    return true
  }

  function snapshot(): ReadonlySet<string> {
    return new Set(keys.value)
  }

  return { keys, isDisliked, toggle, snapshot }
})
