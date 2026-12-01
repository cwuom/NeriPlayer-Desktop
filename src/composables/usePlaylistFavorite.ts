import { ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useToastStore } from '@/stores/toast'
import type { TrackInfo } from '@/types/track'
import {
  isPlaylistFavorite,
  playlistFavoriteKey,
  refreshPlaylistFavorite,
  setPlaylistFavorite,
  type PlaylistFavoriteTarget,
} from '@/modules/library/playlistFavorite'
import { createLogger } from '@/utils/logger'

const log = createLogger('playlist-favorite')

/// 歌单详情页的收藏按钮（对齐 Android 详情页顶栏的收藏）：
/// target 在歌单信息加载出来之前返回 null，按钮此时不可用
export function usePlaylistFavorite(target: () => PlaylistFavoriteTarget | null, tracks: () => TrackInfo[]) {
  const { t } = useI18n()
  const toast = useToastStore()
  const isFavorite = ref(false)
  const busy = ref(false)
  // 切到另一个歌单（同一组件复用）后，旧歌单的查询结果不能写进来
  let generation = 0

  watch(
    () => {
      const current = target()
      return current ? playlistFavoriteKey(current) : ''
    },
    async (key) => {
      const request = ++generation
      isFavorite.value = false
      const current = target()
      if (!key || !current) return
      try {
        const favorite = await isPlaylistFavorite(current)
        if (request === generation) isFavorite.value = favorite
      } catch (error) {
        log.warn('load favorite state failed:', error)
      }
    },
    { immediate: true },
  )

  async function toggle() {
    const current = target()
    if (!current || busy.value) return
    const next = !isFavorite.value
    const request = generation
    busy.value = true
    try {
      await setPlaylistFavorite(current, tracks(), next)
      if (request === generation) isFavorite.value = next
      toast.show(t(next ? 'library.favorite_added' : 'library.favorite_removed'), 'success')
    } catch (error) {
      toast.error(String(error))
    } finally {
      busy.value = false
    }
  }

  /** 歌单完整加载后调用：已收藏的歌单顺带更新名称、封面与曲目快照 */
  function syncLoaded() {
    const current = target()
    if (!current) return
    void refreshPlaylistFavorite(current, tracks()).catch(error => log.warn('refresh favorite failed:', error))
  }

  return { isFavorite, busy, toggle, syncLoaded }
}
