import type { InjectionKey } from 'vue'

export interface KaraokeHandle {
  /** 画出这一刻，返回画面下一次会变的歌词时间；返回当前时间表示下一帧就要，之后不再变时返回 Infinity */
  update(timeMs: number): number
}

/** 舞台每帧驱动已登记的歌词行；返回值用于注销 */
export const KARAOKE_REGISTRY: InjectionKey<(handle: KaraokeHandle) => () => void> = Symbol('desktop-lyrics-karaoke')

/** 暂停时舞台会停表；行重新测量后要靠它补画一帧 */
export const KARAOKE_WAKE: InjectionKey<() => void> = Symbol('desktop-lyrics-karaoke-wake')
