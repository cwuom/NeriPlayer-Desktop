// 歌单按播放情况排序时用的统计。只读一次，不跟着正在听的歌变，不然列表会自己跳
import { shallowRef } from 'vue'
import { usePlaybackStatsStore, type TrackPlays } from '@/stores/playbackStats'
import type { TrackInfo } from '@/types/track'
import { createLogger } from '@/utils/logger'
import { summarizeLogError } from '@/utils/logSanitizer'

const log = createLogger('playlist-sort')

const keyOf = (track: TrackInfo) => `${track.id}\n${track.album}`

export function usePlaylistPlays() {
  const known = shallowRef<ReadonlyMap<string, TrackPlays | null>>(new Map())
  let round = 0

  async function read(tracks: readonly TrackInfo[]) {
    if (!tracks.length) return
    const asked = round
    try {
      const plays = await usePlaybackStatsStore().trackPlays(tracks)
      if (asked !== round) return
      known.value = new Map([...known.value, ...tracks.map((track, index) => [keyOf(track), plays[index] ?? null] as const)])
    } catch (error) {
      log.warn('read plays failed:', summarizeLogError(error))
    }
  }

  /** 全部重读。新的到之前先用旧的，列表不会先散开再排好 */
  function refresh(tracks: readonly TrackInfo[]): Promise<void> {
    round += 1
    return read(tracks)
  }

  /** 歌单分几次加载时，只补还没读过的歌 */
  function addMissing(tracks: readonly TrackInfo[]): Promise<void> {
    return read(tracks.filter(track => !known.value.has(keyOf(track))))
  }

  /** 没听过是 null，还没读到是 undefined */
  const playsOf = (track: TrackInfo) => known.value.get(keyOf(track))

  return { refresh, addMissing, playsOf }
}
