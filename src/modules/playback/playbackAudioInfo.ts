import type { PlaybackLimit } from './playbackFailure'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import type { PlaybackAudioSource } from './playbackSource'

// 当前音频质量信息
export interface AudioInfo {
  bitrate?: number  // kbps
  codec?: string    // e.g. "MP3", "FLAC", "AAC", "Opus"
  format?: string   // 原始格式标识
  source?: PlaybackAudioSource
  /** 模组的名字。内置平台的歌也可能由模组换了音源 */
  sourceName?: string
  qualityKey?: string
  qualityLabel?: string
  qualityOptions?: Array<{ key: string; label: string; detail?: string }>
  /** 只能试听，或者被限制的原因 */
  limit?: PlaybackLimit
  mimeType?: string
  sampleRateHz?: number
  bitDepth?: number
  channelCount?: number
  specLabel?: string
}

export type PlaybackAudioProperties = Pick<AudioInfo, 'bitrate' | 'codec' | 'sampleRateHz' | 'bitDepth' | 'channelCount'>

/** 后端输出流实际用的格式；独占时采样率应当跟着歌曲变 */
export interface AudioOutputFormat {
  /** 建流时请求了独占 */
  exclusiveRequested: boolean
  /** 实际独占着设备；请求了却是 false，说明回退到了共享模式 */
  exclusive: boolean
  sampleRateHz: number
  channels: number
  /** 每个样本的有效位数 */
  bitDepth: number
  float: boolean
}

function parseAudioOutputFormat(raw: unknown): AudioOutputFormat | null {
  if (!raw || typeof raw !== 'object') return null
  const format = raw as AudioOutputFormat
  return Number.isInteger(format.sampleRateHz) && format.sampleRateHz > 0 ? format : null
}

/** 当前输出格式；还没有播放会话时为 null */
export async function loadAudioOutputFormat(): Promise<AudioOutputFormat | null> {
  return parseAudioOutputFormat(await invoke<unknown>('get_audio_output_format'))
}

/** 输出流重建后格式变了就通知；换歌、拔出设备、系统默认设备变化都会触发 */
export function listenAudioOutputFormat(handler: (format: AudioOutputFormat | null) => void): Promise<UnlistenFn> {
  return listen<unknown>('player:output-format', event => handler(parseAudioOutputFormat(event.payload)))
}

export async function loadPlaybackAudioInfo(
  requestGeneration: number,
  isCurrent: () => boolean,
  update: (info: PlaybackAudioProperties) => void,
): Promise<void> {
  if (!isCurrent()) return
  const raw = await invoke<PlaybackAudioProperties | null>('get_playback_audio_info', { requestGeneration })
  if (!isCurrent() || !raw || typeof raw !== 'object') return

  const info: PlaybackAudioProperties = {}
  for (const key of ['bitrate', 'sampleRateHz', 'bitDepth', 'channelCount'] as const) {
    const value = raw[key]
    if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) continue
    if (key !== 'bitrate' && !Number.isInteger(value)) continue
    info[key] = value
  }
  if (typeof raw.codec === 'string' && raw.codec.trim() && raw.codec.trim().toLowerCase() !== 'unknown') {
    info.codec = raw.codec.trim()
  }
  if (Object.keys(info).length > 0) update(info)
}
