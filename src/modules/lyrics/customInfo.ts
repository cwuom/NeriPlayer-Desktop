// 用户改过的歌名、歌手和封面。改之前的样子记在同步载荷的 original* 里，跟着歌单和队列走，重启后也还在
import { originalOf } from '@/modules/mods/app/labels'
import type { LyricPart } from '@/modules/lyrics/syncTrackPayload'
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

export const INFO_LABELS: readonly Label[] = FIELDS.map(({ label }) => label)

function text(payload: Payload | null | undefined, keys: readonly string[]): string | undefined {
  return keys.map(key => payload?.[key]).find((value): value is string => typeof value === 'string' && !!value.trim())
}

/** 写入后标记 CURRENT, 与 Android fromSongItem 一致 */
function markCurrent(payload: Payload): void {
  const version = Number(payload.syncMetadataVersion ?? payload.sync_metadata_version ?? 0)
  if (Number.isFinite(version) && version >= 1) return
  payload.syncMetadataVersion = 1
  delete payload.sync_metadata_version
}

/** 第一次改之前的样子。已经有自定义值却没有原来的，说明原来就是空的，现在显示的不是原来的 */
function remembered(payload: Payload, { custom, original }: typeof FIELDS[number], shown: string | undefined): Payload {
  if (!shown?.trim() || text(payload, custom) !== undefined || original.some(key => payload[key] != null)) return {}
  return { [original[0]]: shown }
}

/** 把一项的新值写进载荷，`shown` 是改之前显示的；空白的值就是清空 */
function writeLabel(payload: Payload, field: typeof FIELDS[number], value: string, shown: string | undefined): void {
  const cleared = !value.trim()
  if (!cleared) Object.assign(payload, remembered(payload, field, shown))
  // 清空的不留自定义值，否则同步以后又会显示出来
  delete payload[field.custom[1]]
  if (cleared) delete payload[field.custom[0]]
  else payload[field.custom[0]] = value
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
  for (const field of FIELDS) {
    const value = updates[field.label]
    if (value !== undefined) writeLabel(base, field, value, original[field.label])
  }
  if (updates.matchedSongId?.trim()) {
    base.matchedSongId = updates.matchedSongId
    delete base.matched_song_id
  }

  markCurrent(base)
  return base
}

/**
 * 清空的歌名和歌手显示歌曲自己的，与 Android、同步以后重建的一样。`shown` 是清空之前显示的。
 * 必须与 Rust `edited_info::shown_after_edit` 一致
 */
export function clearedLabels(
  payload: Payload | null | undefined, info: CustomInfo, shown: Partial<Record<Label, string>>,
): Partial<Record<Label, string>> {
  const cleared = FIELDS.filter(({ label }) => label !== 'coverUrl' && info[label]?.trim() === '')
  return Object.fromEntries(cleared.map(({ label, custom, original, own }) => {
    // 没有自定义值时显示的就是自己的
    const unknown = text(payload, custom) === undefined || label === 'title' ? shown[label] : undefined
    return [label, text(payload, own) ?? text(payload, original) ?? unknown ?? '']
  }))
}

/** 用户改过哪几项 */
export function customLabels(shown: TrackInfo | null | undefined): Label[] {
  if (!shown) return []
  // 旧版清空的歌名留着空的，模组可能又补了一个来显示
  const track = originalOf(shown)
  return FIELDS.filter(({ label, custom, original }) =>
    text(track.syncPayload, custom) !== undefined || (!track[label]?.trim() && text(track.syncPayload, original) !== undefined))
    .map(({ label }) => label)
}

const INFO_KEYS: ReadonlySet<string> = new Set(FIELDS.flatMap(({ custom, original }) => [...custom, ...original]))

/** 后端靠它们找到歌单里的那一首，不会写进去 */
const IDENTITY_KEYS: ReadonlySet<string> = new Set(['id', 'album', 'mediaUri', 'channelId', 'audioId', 'subAudioId'])

function pick(payload: Payload | null | undefined, wanted: (key: string) => boolean): Payload {
  return Object.fromEntries(Object.entries(payload ?? {}).filter(([key]) => wanted(key)))
}

/**
 * 载荷里只留身份和这次改的 `keys`。从播放历史放起的歌，没改的几项都可能比歌单里的旧，
 * 不能一起写回去
 */
export function editedOnly(track: TrackInfo, keys: readonly string[]): TrackInfo & { syncPayload: Payload } {
  return { ...track, syncPayload: pick(track.syncPayload, key => IDENTITY_KEYS.has(key) || keys.includes(key)) }
}

const LYRIC_KEYS = ['lyricSyncEdited', 'lyricSyncRevision']
const LYRIC_PART_KEYS: Record<LyricPart, readonly string[]> = {
  original: ['matchedLyric', 'originalLyric', 'matchedLyricSource'],
  translated: ['matchedTranslatedLyric', 'originalTranslatedLyric'],
  romanized: ['matchedRomanizedLyric', 'originalRomanizedLyric'],
}
const LYRIC_PARTS = Object.keys(LYRIC_PART_KEYS) as LyricPart[]

/** 只留这次改的歌词，`keeps` 是没改的部分；一起归零的还有偏移 */
export function lyricsOnly(track: TrackInfo, keeps: readonly LyricPart[], offset: boolean): TrackInfo {
  const edited = LYRIC_PARTS.filter(part => !keeps.includes(part))
  return editedOnly(track, [
    ...LYRIC_KEYS, ...edited.flatMap(part => LYRIC_PART_KEYS[part]), ...(offset ? ['userLyricOffsetMs'] : []),
  ])
}

/** 载荷里记着的原来的值，没记着是 undefined；null 是还原时有意清空的 */
function recordedOriginal(payload: Payload | null | undefined, original: readonly string[]): unknown {
  return text(payload, original) ?? payload?.[original[0]]
}

/**
 * 载荷里只留这次改的歌曲信息。没有自定义值的也带上 null，后端才知道这一项改过。
 * `restored` 是其中还原的几项，正在播放的那一份没改过时也要让歌单里的还原
 */
export function customInfoOnly(
  track: TrackInfo, fields: readonly (keyof CustomInfo)[], restored: readonly Label[] = [],
): TrackInfo {
  const payload = track.syncPayload
  const edited = editedOnly(track, [])
  for (const { label, custom, original } of FIELDS.filter(field => fields.includes(field.label))) {
    edited.syncPayload[custom[0]] = text(payload, custom) ?? null
    // 没记着原来的就不带，歌单里记着的要留着
    const before = restored.includes(label) ? null : recordedOriginal(payload, original)
    if (before !== undefined) edited.syncPayload[original[0]] = before
  }
  if (fields.includes('matchedSongId')) edited.syncPayload.matchedSongId = payload?.matchedSongId
  return edited
}

/** 换上 `payload`，歌曲信息仍用 `own` 里记着的 */
export function keepingCustomInfo(payload: Payload | undefined, own: Payload | null | undefined): Payload | undefined {
  const info = pick(own, key => INFO_KEYS.has(key))
  return payload || Object.keys(info).length ? { ...pick(payload, key => !INFO_KEYS.has(key)), ...info } : undefined
}

/** 把 `labels` 改回原来的要写入的内容。没改过的字段、歌词、偏移和歌曲编号都不动 */
export function withoutCustomInfo(track: TrackInfo, labels: readonly Label[]): Partial<TrackInfo> {
  const payload: Payload = { ...track.syncPayload }
  const patch: Partial<TrackInfo> = {}
  for (const { label, custom, original, own } of FIELDS) {
    const before = text(payload, original)
    if (!labels.includes(label) || (before === undefined && text(payload, custom) === undefined)) continue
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
