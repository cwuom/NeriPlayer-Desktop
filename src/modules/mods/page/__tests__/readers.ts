import type { TrackInfo } from '@/types/track'
import { fieldsOf, textOf } from '../../read'
import type { ModIcon } from '../../types'
import { BlockReader, type ReaderHost } from '../reader'
import type { BlockByType, PageBlock } from '../model'

export const drawn = (path: string): ModIcon => ({ layers: [{ path, alpha: 1, x: 0, y: 0, scale: 1, rotate: 0, evenOdd: false }] })

const songOf = (value: unknown): TrackInfo | null => {
  const { id, title } = fieldsOf(value)
  return id && title
    ? { id: String(id), title: textOf(title) ?? '', artist: '', album: '', durationMs: 0, coverUrl: '', audioUrl: '', source: 'mod' }
    : null
}

/** 记下说过的话的读取器，图片只认 https://ok.example 和包里的 cover.png */
export function readerOf(taken: Iterable<string> = [], over: Partial<ReaderHost> = {}) {
  const notes: string[] = []
  const reader = new BlockReader({
    picture: url => (url.startsWith('https://ok.example/') || url === 'cover.png' ? `ok:${url}` : ''),
    song: songOf,
    glyph: name => (name === 'Star' ? drawn('M1 1h2') : null),
    note: message => { notes.push(message) },
    ...over,
  }, taken)
  return { reader, notes }
}

export function blockOf<T extends PageBlock['type']>(value: { type: T, [name: string]: unknown }): BlockByType<T> {
  return readerOf().reader.blocks([value])[0] as BlockByType<T>
}
