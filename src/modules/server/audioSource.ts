import { invoke } from '@tauri-apps/api/core'
import type { ServerAudioSource } from './types'

/** 播放和下载都取原文件，不让服务器转码 */
export function fetchServerAudioSource(trackId: string, download = false): Promise<ServerAudioSource> {
  return invoke<ServerAudioSource>('get_subsonic_audio_source', { trackId, download })
}
