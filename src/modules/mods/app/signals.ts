// 播放器的状态换成模组看到的样子。取值和手机版一样
import type { AudioInfo } from '@/modules/playback/playbackAudioInfo'
import type { PlaybackFailureReason } from '@/modules/playback/playbackFailure'
import { levelsOf, preferredQuality } from '../source/levels'
import { usualQuality } from '../source/qualityChoice'
import type { ModSourceSpec } from '../types'

const LOGIN: readonly PlaybackFailureReason[] = ['requires_login', 'mod_sign_in']
const OTHER: readonly PlaybackFailureReason[] = ['stream_error', 'url_error', 'mod_network', 'mod_failed']

/** 放不了的原因，应用自己只分三种 */
export function errorReason(reason: string | null): 'login' | 'unavailable' | 'playback' {
  if (!reason || OTHER.some(item => item === reason)) return 'playback'
  return LOGIN.some(item => item === reason) ? 'login' : 'unavailable'
}

const OUTPUTS: ReadonlyArray<readonly [RegExp, 'speaker' | 'wired' | 'bluetooth' | 'usb']> = [
  [/bluetooth|airpods|buds|蓝牙|藍牙|a2dp|hands-free/i, 'bluetooth'],
  [/\busb\b|\bdac\b/i, 'usb'],
  [/headphone|headset|earphone|耳机|耳機|ヘッドホン|ヘッドフォン|line out/i, 'wired'],
  [/speaker|扬声器|揚聲器|喇叭|スピーカー|built-?in/i, 'speaker'],
]

/** 系统只给设备的名字，照名字猜是哪一种，猜不出来是 other。名字不告诉模组 */
export function outputKind(device: string): string {
  const found = OUTPUTS.find(([name]) => name.test(device))
  return found ? found[1] : 'other'
}

const TIMERS = { countdown: 'countdown', end_of_track: 'song', end_of_queue: 'queue' } as const

export const timerReport = (mode: keyof typeof TIMERS | null, totalMs: number) => ({ mode: mode && TIMERS[mode], totalMs })

function modLevelOf(spec: ModSourceSpec, qualityKey: string) {
  const level = levelsOf(spec).find(({ key }) => key === qualityKey)
  return level ? { quality: level.like.id, level: level.id } : { quality: preferredQuality(qualityKey).id, level: null }
}

/** 按档位给音频的平台才有通用档位，`source` 是这首歌所属模组声明的音源 */
function levelOf({ source, qualityKey }: AudioInfo, spec: ModSourceSpec | null | undefined) {
  if (!qualityKey || source === 'local' || source === 'subsonic') return { quality: null, level: null }
  if (spec) return modLevelOf(spec, qualityKey)
  const settings = { neteaseQuality: qualityKey, qqMusicQuality: qualityKey, biliQuality: qualityKey, youtubeQuality: qualityKey }
  return { quality: usualQuality(source ?? '', settings).id, level: null }
}

export const qualityReport = (info: AudioInfo, spec: ModSourceSpec | null | undefined) => ({
  ...levelOf(info, spec),
  codec: info.codec ?? null,
  bitrateKbps: info.bitrate ?? null,
  sampleRateHz: info.sampleRateHz ?? null,
  bitDepth: info.bitDepth ?? null,
})
