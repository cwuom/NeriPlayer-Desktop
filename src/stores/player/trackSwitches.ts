import { effectScope, ref, watch, type Ref } from 'vue'
import { resolveBiliVideoSkipCid } from '@/modules/playback/biliVideoSkip'
import type { TrackInfo } from '@/types/track'

interface CurrentTrackHolder {
  readonly currentTrack: Pick<TrackInfo, 'id' | 'playlistKey'> & Partial<Pick<TrackInfo, 'album' | 'source' | 'syncPayload'>> | null | undefined
}

const counters = new WeakMap<object, Readonly<Ref<number>>>()

/**
 * 当前曲目（id + playlistKey）每换一次加一，同一个播放器只建一个计数。
 * 同步来的分 P 可能连这两项都一样，再看是哪一集；刚查出是哪一集的不算换
 * watch 放在独立作用域里与播放器同寿命：挂在组件上的话，正在播放页收起、组件卸载后 watch 就停了，
 * 之后的 A → B → A 数不到，换歌前发起的请求又会被当成还在原曲上
 */
export function trackSwitchCounter(player: CurrentTrackHolder): Readonly<Ref<number>> {
  const existing = counters.get(player)
  if (existing) return existing
  const switches = ref(0)
  effectScope(true).run(() => {
    watch(
      [() => player.currentTrack?.id, () => player.currentTrack?.playlistKey, () => resolveBiliVideoSkipCid(player.currentTrack)],
      ([id, key, part], [previousId, previousKey, previousPart]) => {
        if (id !== previousId || key !== previousKey || (part && previousPart && part !== previousPart)) switches.value++
      },
      { flush: 'sync' },
    )
  })
  counters.set(player, switches)
  return switches
}
