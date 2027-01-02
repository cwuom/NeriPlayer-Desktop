<script setup lang="ts">
// 曲目行里的排序依据：哪天添加的、播放了几次、听了多久、上次什么时候听的
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { useStatsFormat } from '@/components/stats/useStatsFormat'
import type { PlaylistSort } from '@/composables/library/usePlaylistSort'
import { useRelativeTime } from '@/composables/library/useRelativeTime'
import { displayAlbum } from '@/modules/library/albumDisplay'
import { isKnownTime } from '@/modules/library/localTrackSort'
import type { TrackInfo } from '@/types/track'
import { hasSortDetail } from './playlistSortText'

const props = defineProps<{
  sort: PlaylistSort
  track: TrackInfo
  /** 这一行别处已经写了专辑 */
  albumShown?: boolean
}>()

const { t, locale } = useI18n()
const { plays: playsText, duration, dateTime } = useStatsFormat()
const relativeTime = useRelativeTime()

/** 悬停时的完整说明，只有写得比较简略的时间需要 */
const detail = computed<{ text: string, full?: string }>(() => {
  const { sort, track } = props
  if (sort.by === 'album') {
    const album = displayAlbum(track.album)
    return { text: album, full: album }
  }
  if (sort.by === 'added') {
    const time = sort.addedAt(track)
    return isKnownTime(time) ? { text: new Date(time).toLocaleDateString(locale.value), full: dateTime(time) } : { text: '' }
  }
  const plays = sort.playsOf(track)
  // 统计还没读到，不能先说没听过
  if (plays === undefined) return { text: '' }
  if (sort.by === 'plays' && plays?.playCount) return { text: playsText(plays.playCount) }
  if (sort.by === 'listened' && plays?.totalListenMs) return { text: duration(plays.totalListenMs) }
  if (sort.by === 'played' && plays?.lastPlayedAt) return { text: relativeTime(plays.lastPlayedAt), full: dateTime(plays.lastPlayedAt) }
  return { text: t('library.playlist_sort_never_played') }
})
</script>

<template>
  <div v-if="hasSortDetail(sort.by, albumShown)" class="track-sort-detail" :title="detail.full">{{ detail.text }}</div>
</template>

<style scoped lang="scss">
/* 宽度和 TrackListHeader 的排序列一致 */
.track-sort-detail {
  flex: 0 0 96px;
  overflow: hidden;
  text-align: right;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: var(--fs-12);
  font-variant-numeric: tabular-nums;
  color: var(--md-on-surface-variant);
}
</style>
