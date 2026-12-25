// 模组给正在放的这首歌选的音质
import type { PlaybackSourceSettings } from '@/modules/playback/playbackSource'
import { findQuality, preferredQuality, type CommonQuality } from './levels'

type Qualities = Pick<PlaybackSourceSettings, 'neteaseQuality' | 'biliQuality' | 'youtubeQuality'>

const PLATFORM_LEVELS: Record<string, string> = { low: 'standard', medium: 'exhigh', high: 'exhigh', very_high: 'exhigh', dolby: 'hires' }

/** 照设置会用的音质。模组只认识四个通用档位，另外两个平台的换成最接近的 */
export function usualQuality(source: string, settings: Qualities): CommonQuality {
  if (source === 'youtube') return preferredQuality(PLATFORM_LEVELS[settings.youtubeQuality] ?? settings.youtubeQuality)
  if (source === 'bilibili') return preferredQuality(PLATFORM_LEVELS[settings.biliQuality] ?? settings.biliQuality)
  return preferredQuality(settings.neteaseQuality)
}

function qualitiesOf({ key }: CommonQuality): Qualities {
  if (key === 'standard') return { neteaseQuality: key, youtubeQuality: 'low', biliQuality: 'low' }
  if (key === 'exhigh') return { neteaseQuality: key, youtubeQuality: 'high', biliQuality: 'high' }
  return { neteaseQuality: key, youtubeQuality: 'very_high', biliQuality: key }
}

const same = (left: Qualities, right: Qualities): boolean => left.neteaseQuality === right.neteaseQuality
  && left.biliQuality === right.biliQuality && left.youtubeQuality === right.youtubeQuality

/** 开始放一首歌时选好，断线重连用的也是它。用户在这期间自己换了音质，就听用户的 */
export class QualityChoice {
  private choice: { trackId: string, chosen: Qualities, settings: Qualities } | null = null

  /** 选了和设置里一样的档位就是没有改，用户选的如果是更细的档位，照旧用它 */
  keep(trackId: string, source: string, settings: Qualities, answer: CommonQuality | null): void {
    const changed = answer && answer !== usualQuality(source, settings)
    this.choice = changed ? { trackId, chosen: qualitiesOf(answer), settings } : null
  }

  forget(): void {
    this.choice = null
  }

  apply(trackId: string, settings: PlaybackSourceSettings): PlaybackSourceSettings {
    const { choice } = this
    return choice && choice.trackId === trackId && same(choice.settings, settings) ? { ...settings, ...choice.chosen } : settings
  }
}

export const readQuality = (value: unknown): CommonQuality => {
  const quality = findQuality(value)
  if (!quality) throw new Error('unknown quality')
  return quality
}
