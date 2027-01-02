import { ref, type Ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { disabledReason, playableSongs } from '@/modules/mods/source/playable'
import { songPartKey } from '@/modules/bilibili/songPart'
import { runPageWork } from '@/modules/persistence/pageWork'
import { useLikedSongsStore } from '@/stores/likedSongs'
import { usePlayerStore } from '@/stores/player'
import { useToastStore } from '@/stores/toast'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'

const log = createLogger('selection-actions')

/** 提示里带撤销时要留久一点，看完再点得到 */
const UNDO_DURATION_MS = 8000

/** 选中的歌接着播放、一次收藏、放进歌单。办成了才退出多选，没办成或取消时选中的歌都留着（对齐 Android SelectionTrayHost）。
 *  `timed` 返回带着原来加入时间的同一批歌，收藏时沿用这些时间；返回 null 时都算刚收藏 */
export function useSelectionActions(
  selected: Readonly<Ref<TrackInfo[]>>,
  leave: () => void,
  timed: () => TrackInfo[] | null = () => null,
) {
  const { t } = useI18n()
  const player = usePlayerStore()
  const liked = useLikedSongsStore()
  const toast = useToastStore()
  /** 上一次还没办完，连点不会办两遍 */
  const busy = ref(false)

  /** 等结果的时候用户可能又选了别的歌，那时不能替他退出多选 */
  function finish(songs: readonly TrackInfo[]) {
    const done = new Set(songs.map(songPartKey))
    if (selected.value.length > 0 && selected.value.every(track => done.has(songPartKey(track)))) leave()
  }

  async function handOver(act: (songs: TrackInfo[]) => Promise<boolean>) {
    const songs = selected.value.map(track => ({ ...track }))
    if (busy.value || songs.length === 0) return
    busy.value = true
    try {
      if (await act(songs)) finish(songs)
    } catch (error) {
      log.error('selection action failed:', error)
      toast.error(t('common.action_failed'))
    } finally {
      busy.value = false
    }
  }

  const playSelectedNext = () => handOver(async songs => {
    const playable = playableSongs(songs)
    if (playable.length === 0) {
      toast.show(disabledReason(songs[0]) ?? '', 'info')
      return false
    }
    const result = await player.addTracksToQueueNext(playable)
    if (!result) return false
    if (result.added > 0) toast.success(t('player.selection_next_done', { count: result.added }, result.added))
    if (result.refused > 0) toast.error(t('player.selection_refused', { count: result.refused }, result.refused))
    // 只选了正在播放的那首时它留在原处，也算办成了
    return result.added > 0 || result.refused === 0
  })

  const favoriteSelected = () => handOver(songs => runPageWork(async () => {
    const imported = timed()
    const marks = await liked.addFavorites(imported ?? songs, !!imported)
    if (marks.length === 0) {
      toast.show(t('player.selection_favorite_already'), 'info')
      return true
    }
    toast.show(t('player.selection_favorite_done', { count: marks.length }, marks.length), 'success', {
      duration: UNDO_DURATION_MS,
      action: { label: t('common.undo'), handler: () => runPageWork(() => undoFavorites(marks)) },
    })
    return true
  }))

  async function undoFavorites(marks: Awaited<ReturnType<typeof liked.addFavorites>>) {
    try {
      if (await liked.undoAddFavorites(marks) > 0) toast.show(t('player.selection_favorite_undone'), 'info')
    } catch (error) {
      log.error('undo favorites failed:', error)
      toast.error(t('common.action_failed'))
    }
  }

  return { playSelectedNext, favoriteSelected, finishSelection: finish }
}
