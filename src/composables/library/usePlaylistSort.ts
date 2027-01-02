// 歌单里的歌曲排序：只改显示和播放的顺序，歌单自己的顺序不动，也不会同步出去。每个歌单各记各的
import { computed, reactive, ref, shallowRef, toValue, watch, type ComputedRef, type MaybeRefOrGetter, type Ref } from 'vue'
import { displayAlbum } from '@/modules/library/albumDisplay'
import { isKnownTime, sortLocalTracks } from '@/modules/library/localTrackSort'
import type { TrackInfo } from '@/types/track'
import { asRecord } from '@/utils/json'
import { createLogger } from '@/utils/logger'
import { usePlaylistPlays } from './usePlaylistPlays'

const log = createLogger('playlist-sort')

const PLAYLIST_SORTS = ['default', 'title', 'artist', 'album', 'duration', 'added', 'plays', 'listened', 'played'] as const
export type PlaylistSortBy = typeof PLAYLIST_SORTS[number]

/** 要读播放统计的几项 */
const PLAYS_SORTS: readonly PlaylistSortBy[] = ['plays', 'listened', 'played']
/** 刚选上时从新到旧、从多到少，和 Android 一样 */
const DESCENDING_FIRST: readonly PlaylistSortBy[] = ['added', ...PLAYS_SORTS]

interface SortChoice { by: PlaylistSortBy, descending: boolean }

const STORAGE_KEY = 'neri:playlist-sort'
/** 只留最近改过的这些歌单，免得越存越多 */
const MAX_REMEMBERED = 300

const isPlaylistSort = (value: unknown): value is PlaylistSortBy => PLAYLIST_SORTS.some(by => by === value)

function readChoices(): Record<string, unknown> {
  try {
    return asRecord(JSON.parse(localStorage.getItem(STORAGE_KEY) ?? '{}')) ?? {}
  } catch (error) {
    log.warn('read playlist sort failed:', error)
    return {}
  }
}

function choiceOf(key: string): SortChoice {
  const saved = asRecord(readChoices()[key])
  return { by: isPlaylistSort(saved?.by) ? saved.by : 'default', descending: saved?.descending === true }
}

function remember(key: string, choice: SortChoice) {
  const { [key]: _previous, ...others } = readChoices()
  const entries = Object.entries(others)
  // 默认顺序不用记
  if (choice.by !== 'default' || choice.descending) entries.push([key, choice])
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(Object.fromEntries(entries.slice(-MAX_REMEMBERED))))
  } catch (error) {
    log.warn('save playlist sort failed:', error)
  }
}

/** `playlistKey` 为 null 时沿用上一个：离场动画期间旧页面还在，路由却已经换了 */
export function usePlaylistSort(playlistKey: MaybeRefOrGetter<string | null>) {
  let key = toValue(playlistKey) ?? ''
  const choice = ref(choiceOf(key))
  watch(() => toValue(playlistKey), (next) => {
    if (next === null || next === key) return
    key = next
    choice.value = choiceOf(next)
  }, { flush: 'sync' })

  const addedAtOf = shallowRef((track: TrackInfo) => track.addedAt)
  const hasAddedTimes = shallowRef<Ref<boolean>>()
  const options = computed(() => PLAYLIST_SORTS.filter(by => by !== 'added' || hasAddedTimes.value?.value))
  /** 记着按添加时间排、这次却没有时间可用时，按默认顺序显示，方向也不沿用，记住的选择不丢 */
  const shown = computed<SortChoice>(() => (options.value.includes(choice.value.by) ? choice.value : { by: 'default', descending: false }))
  const by = computed(() => shown.value.by)
  const descending = computed(() => shown.value.descending)
  const active = computed(() => by.value !== 'default' || descending.value)
  const { refresh, addMissing, playsOf } = usePlaylistPlays()

  function change(next: Partial<SortChoice>) {
    choice.value = { by: by.value, descending: descending.value, ...next }
    remember(key, choice.value)
  }

  function sortBy(next: PlaylistSortBy) {
    if (next !== by.value) change({ by: next, descending: DESCENDING_FIRST.includes(next) })
  }

  function sortRow(track: TrackInfo) {
    const plays = playsOf(track)
    return {
      track, title: track.title, artist: track.artist, album: displayAlbum(track.album),
      durationMs: track.durationMs, addedAt: addedAtOf.value(track),
      plays: plays?.playCount, listened: plays?.totalListenMs, played: plays?.lastPlayedAt,
    }
  }

  /** 排好的歌单。默认顺序时就是传进来的那一份 */
  function apply(
    source: Ref<TrackInfo[]>, addedAt: (track: TrackInfo) => number | undefined = track => track.addedAt,
  ): ComputedRef<TrackInfo[]> {
    addedAtOf.value = addedAt
    hasAddedTimes.value = computed(() => source.value.some(track => isKnownTime(addedAt(track))))
    watch([by, source], ([next, tracks], [previous]) => {
      if (!PLAYS_SORTS.includes(next)) return
      void (next === previous ? addMissing(tracks) : refresh(tracks))
    }, { immediate: true })
    return computed(() => (active.value
      ? sortLocalTracks(source.value.map(sortRow), by.value, descending.value).map(row => row.track)
      : source.value))
  }

  return reactive({
    options, by, descending, active, apply, sortBy, playsOf,
    addedAt: (track: TrackInfo) => addedAtOf.value(track),
    setDescending: (next: boolean) => change({ descending: next }),
  })
}

export type PlaylistSort = ReturnType<typeof usePlaylistSort>
