// 放不了时给用户看的话：模组写了的照原样显示，其余用应用自己的说法
import { serverErrorCode } from '@/modules/server/errors'
import { summarizeLogError } from '@/utils/logSanitizer'
import { modFailureText, playbackFailureMessageKey, poTokenUnavailableCode, type PlaybackFailureReason } from '../playbackFailure'

type Translate = (key: string, params?: unknown[] | Record<string, unknown>) => string

/** 解析成功、开始读流才失败的服务器歌曲没有 reason，类别在错误信息里 */
function streamErrorText(message: string, translate: Translate): string {
  if (serverErrorCode(message)) return translate(playbackFailureMessageKey('server_error', message))
  return translate('player.play_failed', { msg: message })
}

/** 取流失败按原因给出与 Android 一致的提示；其他错误（解码、设备）保留原始信息 */
export function playbackFailureText(reason: PlaybackFailureReason | null, message: string, translate: Translate): string {
  if (!reason || reason === 'stream_error') return streamErrorText(message, translate)
  const modText = modFailureText(reason, message, translate)
  if (modText) return modText
  if (reason === 'url_error') return translate('player.playback_url_error', { msg: summarizeLogError(message) })
  if (reason === 'po_token_unavailable') {
    return translate(playbackFailureMessageKey(reason, message), { code: poTokenUnavailableCode(message) ?? 'timeout' })
  }
  return translate(playbackFailureMessageKey(reason, message))
}
