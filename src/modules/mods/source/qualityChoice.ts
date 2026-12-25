// 模组给正在放的这首歌选的音质
import type { PlaybackSourceSettings } from '@/modules/playback/playbackSource'
import { commonOf, findQuality, levelCandidates, preferredQuality, type CommonQuality, type ModLevel } from './levels'

/** `modQuality` 只有模组的歌才有，是它现在会用的那一档 */
type Qualities = Pick<PlaybackSourceSettings, 'neteaseQuality' | 'qqMusicQuality' | 'biliQuality' | 'youtubeQuality' | 'modQuality'>

const PLATFORM_LEVELS: Record<string, string> = { low: 'standard', medium: 'exhigh', high: 'exhigh', very_high: 'exhigh', dolby: 'hires' }

/** 有自己一套档位的平台各看哪一项设置，其他的都跟着网易云那一项 */
const OWN_SETTING: Record<string, Exclude<keyof Qualities, 'modQuality'>> = { youtube: 'youtubeQuality', bilibili: 'biliQuality', qq: 'qqMusicQuality' }

/** 照设置会用的音质。模组只认识四个通用档位，别的平台和音源自己的都换成最接近的 */
export function usualQuality(source: string, settings: Qualities, levels: readonly ModLevel[] = []): CommonQuality {
  if (settings.modQuality) return commonOf(levels, settings.modQuality)
  const own = OWN_SETTING[source]
  if (!own) return preferredQuality(settings.neteaseQuality)
  return preferredQuality(PLATFORM_LEVELS[settings[own]] ?? settings[own])
}

/** QQ 音乐最高只到无损 */
function qualitiesOf({ key }: CommonQuality): Qualities {
  if (key === 'standard') return { neteaseQuality: key, qqMusicQuality: key, youtubeQuality: 'low', biliQuality: 'low' }
  if (key === 'exhigh') return { neteaseQuality: key, qqMusicQuality: 'high', youtubeQuality: 'high', biliQuality: 'high' }
  return { neteaseQuality: key, qqMusicQuality: 'lossless', youtubeQuality: 'very_high', biliQuality: key }
}

const SETTINGS = ['neteaseQuality', 'qqMusicQuality', 'biliQuality', 'youtubeQuality', 'modQuality'] as const
const same = (left: Qualities, right: Qualities): boolean => SETTINGS.every(setting => left[setting] === right[setting])

/** 开始放一首歌时选好，断线重连用的也是它。用户在这期间自己换了音质，就听用户的 */
export class QualityChoice {
  private choice: { trackId: string, chosen: Qualities, settings: Qualities } | null = null
  private asking = 0

  /** 开始问这一首。返回的函数说问到的还算不算数：问的时候可能已经换了歌，或者用户自己换了音质 */
  begin(): () => boolean {
    this.forget()
    const mine = this.asking
    return () => mine === this.asking
  }

  /** 选了和设置里一样的档位就是没有改，用户选的如果是更细的档位，照旧用它 */
  keep(trackId: string, source: string, settings: Qualities, answer: CommonQuality | null, levels: readonly ModLevel[] = []): void {
    const changed = answer && answer !== usualQuality(source, settings, levels)
    this.choice = changed ? { trackId, chosen: qualitiesOf(answer), settings } : null
    if (this.choice && settings.modQuality) this.choice.chosen.modQuality = levelCandidates(levels, this.choice.chosen.neteaseQuality)[0].key
  }

  forget(): void {
    this.asking++
    this.choice = null
  }

  /** `now` 和选的时候给 `keep` 的是同样的算法，用来看用户后来有没有自己换过 */
  apply(trackId: string, settings: PlaybackSourceSettings, now: Qualities = settings): PlaybackSourceSettings {
    const { choice } = this
    return choice && choice.trackId === trackId && same(choice.settings, now) ? { ...settings, ...choice.chosen } : settings
  }
}

export const readQuality = (value: unknown): CommonQuality => {
  const quality = findQuality(value)
  if (!quality) throw new Error('unknown quality')
  return quality
}
