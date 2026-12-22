/** 复制歌词时可以带上的内容，顺序就是每句里的先后 */
export const LYRIC_COPY_PARTS = ['text', 'translation', 'roman'] as const
export type LyricCopyPart = typeof LYRIC_COPY_PARTS[number]

/** 一句歌词的原文、译文与音译；没有的为空串 */
export type LyricCopyLine = Record<LyricCopyPart, string>

const STORAGE_KEY = 'lyric-copy-parts'

/** 按句排列：每句的原文、译文、音译各占一行 */
export function lyricCopyText(lines: LyricCopyLine[], parts: ReadonlySet<LyricCopyPart>): string {
  return lines
    .flatMap(line => LYRIC_COPY_PARTS.filter(part => parts.has(part)).map(part => line[part].trim()))
    .filter(Boolean)
    .join('\n')
}

/** 上次选的复制内容；没选过时只复制原文 */
export function readLyricCopyParts(storage: Pick<Storage, 'getItem'> | undefined = globalThis.localStorage): Set<LyricCopyPart> {
  try {
    const saved = storage?.getItem(STORAGE_KEY)?.split(',') ?? []
    const parts = LYRIC_COPY_PARTS.filter(part => saved.includes(part))
    return new Set(parts.length ? parts : ['text'])
  } catch {
    return new Set(['text'])
  }
}

export function writeLyricCopyParts(
  parts: ReadonlySet<LyricCopyPart>,
  storage: Pick<Storage, 'setItem'> | undefined = globalThis.localStorage,
): void {
  try {
    storage?.setItem(STORAGE_KEY, [...parts].join(','))
  } catch {
    // 存不下只是下次打开回到默认，不影响这次复制
  }
}
