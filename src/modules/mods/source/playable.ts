// 模组说放不了的歌，值是写给用户看的原因
import type { TrackInfo } from '@/types/track'

export const disabledReason = (track: TrackInfo): string | null => track.modInfo?.disabled || null

/** 放不了的不进队列，不然放到它时会停下来。都放得了时就是原来那个数组 */
export const playableSongs = (tracks: TrackInfo[]): TrackInfo[] =>
  (tracks.some(disabledReason) ? tracks.filter(track => !disabledReason(track)) : tracks)

const TONES = new Map([
  ['primary', '--md-primary'], ['info', '--md-primary'], ['secondary', '--md-secondary'], ['success', '--md-secondary'],
  ['tertiary', '--md-tertiary'], ['warning', '--md-tertiary'], ['error', '--md-error'], ['danger', '--md-error'],
])

/** 标签的颜色跟着主题走，不认识的名字用普通的次要文字颜色 */
export const toneColor = (tone: string | undefined): string => `var(${TONES.get(tone ?? '') ?? '--md-on-surface-variant'})`
