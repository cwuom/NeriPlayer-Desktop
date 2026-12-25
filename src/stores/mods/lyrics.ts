// 模组歌曲自己的歌词，以及模组对任何歌词的修改
import { invoke } from '@tauri-apps/api/core'
import { lyricTexts } from '@/modules/mods/app/lyrics'
import { callMod, reportToMod } from '@/modules/mods/api'
import { foldHook } from '@/modules/mods/hooks'
import { fieldsOf, isFields, textOf } from '@/modules/mods/read'
import { mapBackendLyrics, mergeParsedLyricsWithRomanization, mergeParsedLyricsWithTranslations } from '@/modules/lyrics/lyricsFormat'
import type { FetchedLyrics } from '@/modules/lyrics/lyricsFetch'
import type { ModLyricsPort } from '@/modules/lyrics/modLyrics'
import type { LyricLine, TrackInfo } from '@/types/track'
import { answeringOf } from './app/follow'
import { describeSong, shareSong } from './songs'
import { sourceFor } from './streams'

const parse = async (content: string | null): Promise<LyricLine[]> =>
  content?.trim() ? mapBackendLyrics(await invoke<unknown>('parse_lrc_content', { content })) : []

/** 翻译和音译读不出来时只少了它们自己 */
const parseSecondary = (content: string | null): Promise<LyricLine[]> => parse(content).catch(() => [])

/** 模组没有歌词时是 null，由应用照歌名去找 */
export async function fetchModLyrics(track: TrackInfo): Promise<FetchedLyrics | null> {
  const source = sourceFor(track, 'lyric')
  if (!source) return null
  const modId = source.mod.manifest.id
  try {
    const answer = await callMod(modId, 'source.lyric', { song: describeSong(track) })
    const fields = isFields(answer) ? answer : { lyric: answer }
    const lines = await parse(textOf(fields.lyric))
    if (!lines.length) return null
    const translated = mergeParsedLyricsWithTranslations(lines, await parseSecondary(textOf(fields.translated)))
    return { source: 'mod', lines: mergeParsedLyricsWithRomanization(translated, await parseSecondary(textOf(fields.romanized))) }
  } catch (error) {
    reportToMod(modId, 'w', `source.lyric: ${error instanceof Error ? error.message : String(error)}`).catch(() => {})
    return null
  }
}

type LyricKind = 'original' | 'translation' | 'romanization'

/** 没有改时是 null */
async function changed(track: TrackInfo, kind: LyricKind, lyric: string | null): Promise<LyricLine[] | null> {
  if (!lyric) return null
  const song = shareSong(track)
  const next = await foldHook('lyrics.load', lyric, (_, current, answer) => {
    const text = textOf(isFields(answer) ? fieldsOf(answer).lyric : answer)
    return text ?? current
  }, current => ({ song, kind, lyric: current }))
  return next === lyric ? null : parse(next)
}

/** 没有改过的那几行保留原来的，逐字时间还在 */
function keepSame(lines: readonly LyricLine[], next: readonly LyricLine[]): LyricLine[] {
  const known = new Map(lines.map(line => [`${line.startMs}|${line.text.trim()}`, line]))
  return next.map(line => known.get(`${line.startMs}|${line.text.trim()}`) ?? line)
}

/** 模组改过的歌词，都没改时是 null */
export async function changeLyrics(track: TrackInfo, lines: readonly LyricLine[]): Promise<LyricLine[] | null> {
  const texts = lyricTexts(lines)
  const [original, translation, romanization] = await Promise.all([
    changed(track, 'original', texts.lyric), changed(track, 'translation', texts.translated), changed(track, 'romanization', texts.romanized),
  ])
  if (!original && !translation && !romanization) return null
  let next = original ? carryOver(lines, keepSame(lines, original)) : [...lines]
  if (translation) next = mergeParsedLyricsWithTranslations(next.map(line => ({ ...line, translation: undefined })), translation)
  if (romanization) next = mergeParsedLyricsWithRomanization(next.map(line => ({ ...line, roman: undefined })), romanization)
  return next
}

/** 只改了原文时，翻译和音译照旧跟着原来的时间走 */
function carryOver(lines: readonly LyricLine[], next: LyricLine[]): LyricLine[] {
  const side = (read: (line: LyricLine) => string | undefined) => lines.map(line => ({ ...line, text: read(line) ?? '' }))
  const translated = mergeParsedLyricsWithTranslations(next, side(line => line.translation))
  return mergeParsedLyricsWithRomanization(translated, side(line => line.roman))
}

/** 界面取词时给的都是完整的曲目 */
export const modLyricsPort: ModLyricsPort = {
  fetch: track => fetchModLyrics(track as TrackInfo),
  change: (track, lines) => changeLyrics(track as TrackInfo, lines),
  changers: () => answeringOf('lyrics.load'),
}
