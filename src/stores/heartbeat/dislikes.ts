import { defineStore } from 'pinia'
import { computed, shallowRef } from 'vue'
import type { DislikeEntry } from '@/modules/netease/dislikedArtists'
import { DislikeRules } from '@/modules/netease/dislikeRules'
import { hasUserDataBackend, persistUserData, preloadedUserData } from '@/modules/persistence/userData'
import { createLogger } from '@/utils/logger'

const log = createLogger('dislikes')

/**
 * 「不喜欢」的歌曲和歌手。名单存在同步归档里，和 Android 共用，
 * 手机上设的次数、天数限制在这里同样生效；桌面端新标记的一律永久屏蔽
 */
export const useDislikesStore = defineStore('dislikes', () => {
  const entries = shallowRef<DislikeEntry[]>(preloadedUserData()?.dislikes ?? [])
  const rules = computed(() => new DislikeRules(entries.value))

  /** 改名单的命令都返回改完的整份名单 */
  async function apply(edit: Promise<DislikeEntry[]>) {
    entries.value = await edit
  }

  /** 一批歌被采用后记一次跳过，返回次数刚用完、需要提示的条目 */
  async function recordOutcome(rejected: DislikeEntry[], released: DislikeEntry[]): Promise<DislikeEntry[]> {
    const outcome = await persistUserData<{ entries: DislikeEntry[]; released: DislikeEntry[] }>(
      'record_dislike_outcome', { rejected, released })
    entries.value = outcome.entries
    return outcome.released
  }

  /** 同步落库后重读。和标记排在同一条写入队列里，同步期间点的标记不会被旧结果盖掉 */
  async function reload() {
    if (!hasUserDataBackend()) return
    try {
      entries.value = await persistUserData<DislikeEntry[]>('get_dislikes', {})
    } catch (error) {
      log.warn('reload dislikes failed:', error)
    }
  }

  return { entries, rules, apply, recordOutcome, reload }
})
