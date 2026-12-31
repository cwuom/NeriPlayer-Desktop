import { defineStore } from 'pinia'
import { computed } from 'vue'
import type { DislikeArtistChoice } from '@/modules/netease/dislikedArtists'
import { persistUserData } from '@/modules/persistence/userData'
import { useDislikesStore } from './dislikes'

/** 名单里的歌手 */
export const useDislikedArtistsStore = defineStore('dislikedArtists', () => {
  const dislikes = useDislikesStore()
  const keys = computed(() => new Set(dislikes.entries.filter(entry => entry.kind === 'ARTIST').map(entry => entry.key)))

  function isDisliked(choice: DislikeArtistChoice): boolean {
    return choice.keys.some(key => keys.value.has(key))
  }

  /** 切换标记，返回切换后是否处于「不喜欢」；取消时连旧键一起移除，否则播放时仍会被旧键拦下 */
  async function toggle(choice: DislikeArtistChoice): Promise<boolean> {
    const marked = choice.keys.filter(key => keys.value.has(key))
    const disliked = marked.length === 0
    await dislikes.apply(persistUserData('set_artist_dislike', {
      keys: disliked ? choice.keys.slice(0, 1) : marked,
      name: choice.name,
      disliked,
    }))
    return disliked
  }

  return { isDisliked, toggle }
})
