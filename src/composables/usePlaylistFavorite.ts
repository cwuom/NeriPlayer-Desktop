import { computed, getCurrentScope, onScopeDispose, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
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
  const saving = ref(false)
  // 状态没查回来（或查询失败）时 isFavorite 只是默认的 false，此时允许点击会把已收藏的歌单再收藏一次
  const stateUnknown = ref(false)
  const busy = computed(() => saving.value || stateUnknown.value)
  // 切到另一个歌单或点了收藏后，更早发出的查询结果不能再写进来
  let generation = 0
  // 详情页卸载后，仍在路上的旧加载完成时 target() 会读到新路由的 id，再刷新会把旧歌单写进新歌单的收藏
  let disposed = false
  let unlisten: UnlistenFn | undefined
  if (getCurrentScope()) onScopeDispose(() => { disposed = true; unlisten?.() })

  async function readState(current: PlaylistFavoriteTarget) {
    const request = ++generation
    try {
      const favorite = await isPlaylistFavorite(current)
      if (request !== generation || disposed) return
      isFavorite.value = favorite
      stateUnknown.value = false
    } catch (error) {
      log.warn('load favorite state failed:', error)
    }
  }

  watch(
    () => {
      const current = target()
      return current ? playlistFavoriteKey(current) : ''
    },
    (key) => {
      ++generation
      isFavorite.value = false
      const current = target()
      stateUnknown.value = !!key && !!current
      if (stateUnknown.value && current) void readState(current)
    },
    { immediate: true },
  )

  // 后台 GitHub / WebDAV 同步可能在详情页开着时改掉收藏状态；不重查的话下次点击会重复同步已做过的操作
  void listen('playlists-changed', () => {
    const current = target()
    if (current && !saving.value) void readState(current)
  }).then((stop) => {
    if (disposed) stop()
    else unlisten = stop
  }).catch(error => log.warn('listen playlists-changed failed:', error))

  async function toggle() {
    const current = target()
    if (!current || busy.value) return
    const next = !isFavorite.value
    const request = ++generation
    saving.value = true
    try {
      await setPlaylistFavorite(current, tracks(), next)
      if (request === generation) isFavorite.value = next
      toast.show(t(next ? 'library.favorite_added' : 'library.favorite_removed'), 'success')
    } catch (error) {
      toast.error(String(error))
    } finally {
      saving.value = false
    }
  }

  /** 歌单完整加载后调用：已收藏的歌单顺带更新名称、封面与曲目快照 */
  function syncLoaded() {
    const current = disposed ? null : target()
    if (!current) return
    void refreshPlaylistFavorite(current, tracks()).catch(error => log.warn('refresh favorite failed:', error))
  }

  return { isFavorite, busy, toggle, syncLoaded }
}
