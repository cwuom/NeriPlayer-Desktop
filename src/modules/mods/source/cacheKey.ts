import { sha256Hex } from './sha256'
import { MOD_SOURCE } from '../songRef'

const digests = new Map<string, string>()
const MAX_DIGESTS = 256

/** 模组自定义的编号可能很长，缓存键只取摘要，和 Android 的 ModSongRef.cacheKey 一样 */
function digestOf(trackId: string): string {
  const known = digests.get(trackId)
  if (known) return known
  const digest = sha256Hex(trackId.slice(MOD_SOURCE.length + 1)).slice(0, 32)
  if (digests.size >= MAX_DIGESTS) digests.delete(digests.keys().next().value as string)
  digests.set(trackId, digest)
  return digest
}

/** `trackId` 是 `mod:v1:…` */
export const modSongCacheKey = (trackId: string, quality: string): string => `mod-${digestOf(trackId)}-${quality}`
