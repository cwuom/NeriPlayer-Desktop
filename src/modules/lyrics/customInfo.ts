// 用户改过的歌名、歌手和封面。改之前的样子记在同步载荷的 original* 里，跟着歌单和队列走，重启后也还在
import type { TrackInfo } from '@/types/track'

type Payload = Record<string, unknown>

/** 展示字段，以及它在载荷里的自定义值、改之前的值和歌曲自己的值 */
const FIELDS = [
  { label: 'title', custom: ['customName', 'custom_name'], original: ['originalName', 'original_name'], own: ['name'] },
  { label: 'artist', custom: ['customArtist', 'custom_artist'], original: ['originalArtist', 'original_artist'], own: ['artist'] },
  { label: 'coverUrl', custom: ['customCoverUrl', 'custom_cover_url'], original: ['originalCoverUrl', 'original_cover_url'], own: ['coverUrl', 'cover_url'] },
] as const

function text(payload: Payload | undefined, keys: readonly string[]): string | undefined {
  return keys.map(key => payload?.[key]).find((value): value is string => typeof value === 'string' && !!value.trim())
}

export function hasCustomInfo(track: Pick<TrackInfo, 'syncPayload'> | null | undefined): boolean {
  return FIELDS.some(({ custom }) => text(track?.syncPayload, custom) !== undefined)
}

/** 改回原来的歌名、歌手和封面要写入的内容。歌词、偏移和歌曲编号都不动 */
export function withoutCustomInfo(track: TrackInfo): Partial<TrackInfo> {
  const payload: Payload = { ...track.syncPayload }
  const patch: Partial<TrackInfo> = {}
  for (const { label, custom, original, own } of FIELDS) {
    const before = text(payload, original)
    if (before !== undefined || text(payload, custom) !== undefined) {
      // 原来没有歌手或封面的歌，记不下原来的值；歌名不会是空的
      patch[label] = before ?? text(payload, own) ?? (label === 'title' ? track.title : '')
    }
    // 写成 null 才是有意清空：不带这一项，后端会留着歌单里的旧值
    const [customKey, customSnake] = custom
    const [originalKey, originalSnake] = original
    payload[customKey] = null
    payload[originalKey] = null
    delete payload[customSnake]
    delete payload[originalSnake]
  }
  return { ...patch, syncPayload: payload }
}
