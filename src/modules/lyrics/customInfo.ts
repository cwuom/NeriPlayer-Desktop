// 用户改过的歌名、歌手和封面。改之前的样子记在同步载荷的 original* 里，跟着歌单和队列走，重启后也还在
import type { TrackInfo } from '@/types/track'

type Payload = Record<string, unknown>
type Label = 'title' | 'artist' | 'coverUrl'
export type CustomInfo = Partial<Record<Label, string>> & { matchedSongId?: string }

/** 展示字段，以及它在载荷里的自定义值、改之前的值和歌曲自己的值 */
const FIELDS = [
  { label: 'title', custom: ['customName', 'custom_name'], original: ['originalName', 'original_name'], own: ['name'] },
  { label: 'artist', custom: ['customArtist', 'custom_artist'], original: ['originalArtist', 'original_artist'], own: ['artist'] },
  { label: 'coverUrl', custom: ['customCoverUrl', 'custom_cover_url'], original: ['originalCoverUrl', 'original_cover_url'], own: ['coverUrl', 'cover_url'] },
] as const

function text(payload: Payload | null | undefined, keys: readonly string[]): string | undefined {
  return keys.map(key => payload?.[key]).find((value): value is string => typeof value === 'string' && !!value.trim())
}

/**
 * 把匹配/编辑得到的 歌曲名/歌手/封面 写入 syncPayload 的 custom* 字段
 * 首次覆盖时保留 original*, 对齐 Android SongItem customName/customArtist/customCoverUrl
 */
export function withUpdatedCustomInfoPayload(
  payload: Payload | null | undefined,
  updates: CustomInfo,
  original: Partial<Record<Label, string>>,
): Payload {
  const base: Payload = { ...payload }
  for (const { label, custom, original: before } of FIELDS) {
    const value = updates[label]
    if (value === undefined) continue
    // 清空的歌名和歌手不存自定义值，但要记下原来的才能还原。清空的封面不记：显示封面时会拿它来补
    const remembers = !!value.trim() || label !== 'coverUrl'
    // 已经有自定义值，说明原来就是空的，现在显示的不是原来的
    if (remembers && text(base, custom) === undefined && before.every(key => base[key] == null) && original[label]?.trim()) {
      base[before[0]] = original[label]
    }
    if (!value.trim()) continue
    base[custom[0]] = value
    delete base[custom[1]]
  }
  if (updates.matchedSongId?.trim()) {
    base.matchedSongId = updates.matchedSongId
    delete base.matched_song_id
  }

  // 写入后标记 CURRENT, 与 Android fromSongItem 一致
  const version = Number(base.syncMetadataVersion ?? base.sync_metadata_version ?? 0)
  if (!Number.isFinite(version) || version < 1) {
    base.syncMetadataVersion = 1
    delete base.sync_metadata_version
  }
  return base
}

export function hasCustomInfo(track: TrackInfo | null | undefined): boolean {
  return !!track && FIELDS.some(({ label, custom, original }) =>
    text(track.syncPayload, custom) !== undefined || (!track[label]?.trim() && text(track.syncPayload, original) !== undefined))
}

/** 改回原来的歌名、歌手和封面要写入的内容。没改过的字段、歌词、偏移和歌曲编号都不动 */
export function withoutCustomInfo(track: TrackInfo): Partial<TrackInfo> {
  const payload: Payload = { ...track.syncPayload }
  const patch: Partial<TrackInfo> = {}
  for (const { label, custom, original, own } of FIELDS) {
    const before = text(payload, original)
    if (before === undefined && text(payload, custom) === undefined) continue
    // 原来没有歌手或封面的歌，没有原来的值可记；歌名不会是空的
    patch[label] = before ?? text(payload, own) ?? (label === 'title' ? track.title : '')
    // 写成 null 才是有意清空：不带这一项，后端会留着歌单里的旧值
    payload[custom[0]] = null
    payload[original[0]] = null
    delete payload[custom[1]]
    delete payload[original[1]]
  }
  return Object.keys(patch).length ? { ...patch, syncPayload: payload } : patch
}
