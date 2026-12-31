import { defineStore } from 'pinia'
import { computed } from 'vue'
import { heartbeatKey } from '@/modules/playback/heartbeat'
import { persistUserData } from '@/modules/persistence/userData'
import type { TrackInfo } from '@/types/track'
import { useDislikesStore } from './dislikes'

/** 名单里的歌曲。网易云没有对应接口，标记只在自己的设备之间同步 */
export const useDislikedSongsStore = defineStore('dislikedSongs', () => {
  const dislikes = useDislikesStore()
  const keys = computed(() => new Set(dislikes.entries.filter(entry => entry.kind === 'SONG').map(entry => entry.key)))

  function isDisliked(track: Pick<TrackInfo, 'id'> | null | undefined): boolean {
    return !!track && keys.value.has(heartbeatKey(track))
  }

  /** 切换标记，返回切换后是否处于「不喜欢」 */
  async function toggle(track: Pick<TrackInfo, 'id' | 'title' | 'artist'>): Promise<boolean> {
    const disliked = !isDisliked(track)
    await dislikes.apply(persistUserData('set_song_dislike', {
      key: heartbeatKey(track), title: track.title, artist: track.artist, disliked,
    }))
    return disliked
  }

  return { isDisliked, toggle }
})
