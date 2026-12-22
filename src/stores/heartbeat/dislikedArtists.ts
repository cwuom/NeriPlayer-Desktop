import { defineStore } from 'pinia'
import { computed, shallowRef } from 'vue'
import type { DislikeArtistChoice, DislikeEntry } from '@/modules/netease/dislikedArtists'
import { hasUserDataBackend, persistUserData, preloadedUserData } from '@/modules/persistence/userData'
import { createLogger } from '@/utils/logger'

const log = createLogger('disliked-artists')

/**
 * 心动模式「不喜欢」的歌手。名单存在同步归档里，和 Android 共用，
 * 手机上设的次数、天数限制在这里同样生效；桌面端新标记的一律永久屏蔽
 */
export const useDislikedArtistsStore = defineStore('dislikedArtists', () => {
  const entries = shallowRef<DislikeEntry[]>(preloadedUserData()?.dislikedArtists ?? [])
  const keys = computed(() => new Set(entries.value.map(entry => entry.key)))

  function isDisliked(choice: DislikeArtistChoice): boolean {
    return choice.keys.some(key => keys.value.has(key))
  }

  /** 切换标记，返回切换后是否处于「不喜欢」；取消时连旧键一起移除，否则播放时仍会被旧键拦下 */
  async function toggle(choice: DislikeArtistChoice): Promise<boolean> {
    const marked = choice.keys.filter(key => keys.value.has(key))
    const disliked = marked.length === 0
    entries.value = await persistUserData<DislikeEntry[]>('set_artist_dislike', {
      keys: disliked ? choice.keys.slice(0, 1) : marked,
      name: choice.name,
      disliked,
    })
    return disliked
  }

  /** 一批推荐被采用后记一次跳过，返回次数刚用完、需要提示的歌手 */
  async function recordOutcome(rejected: DislikeEntry[], released: DislikeEntry[]): Promise<DislikeEntry[]> {
    const outcome = await persistUserData<{ entries: DislikeEntry[]; released: DislikeEntry[] }>(
      'record_artist_dislike_outcome', { rejected, released })
    entries.value = outcome.entries
    return outcome.released
  }

  /** 同步落库后重读。和标记排在同一条写入队列里，同步期间点的标记不会被旧结果盖掉 */
  async function reload() {
    if (!hasUserDataBackend()) return
    try {
      entries.value = await persistUserData<DislikeEntry[]>('get_disliked_artists', {})
    } catch (error) {
      log.warn('reload disliked artists failed:', error)
    }
  }

  return { entries, isDisliked, toggle, recordOutcome, reload }
})
