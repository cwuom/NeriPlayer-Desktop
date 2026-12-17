// 连续播放了一小会儿才开始识别：快速切歌时不会每一首都联网和分析
import { watch } from 'vue'

export const STEADY_PLAYBACK_MS = 2_500

export interface SteadyPlaybackState<T> {
  key: string
  track: T
  /** 已经出声；切歌后还在加载的不算 */
  playing: boolean
}

/** 每首歌稳定播放后回调一次；返回值停止监听 */
export function watchSteadyPlayback<T>(
  state: () => SteadyPlaybackState<T> | null,
  onSteady: (track: T) => void,
): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null
  let handledKey: string | null = null
  const cancel = () => {
    if (timer !== null) clearTimeout(timer)
    timer = null
  }
  const stop = watch(
    () => {
      const current = state()
      return [current?.key ?? null, current?.playing ?? false] as const
    },
    ([key, playing]) => {
      cancel()
      if (key !== handledKey) handledKey = null
      if (key === null || !playing || handledKey === key) return
      timer = setTimeout(() => {
        timer = null
        const current = state()
        if (current?.key !== key || !current.playing) return
        handledKey = key
        onSteady(current.track)
      }, STEADY_PLAYBACK_MS)
    },
    { immediate: true },
  )
  return () => {
    stop()
    cancel()
  }
}
