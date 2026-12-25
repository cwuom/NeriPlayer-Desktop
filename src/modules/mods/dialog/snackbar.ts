// 屏幕底部的一条提示。一条一条地显示，应用没开在眼前时不显示
import { ModFailure } from '../failure'
import { clamp, numberOf, textOf, type Fields } from '../read'
import type { GlyphLookup } from '../page/glyphs'
import type { ModSnackbar, ModTone } from './model'
import { readIcon } from './reader'

const MAX_TEXT = 200
const MAX_ACTION = 20
const NAMED_MILLIS = new Map([['', 4_000], ['short', 4_000], ['long', 8_000]])
const [LEAST_MILLIS, MOST_MILLIS] = [1_500, 15_000]
const TONES: readonly ModTone[] = ['normal', 'success', 'warning', 'error']

const wordsIn = (source: Fields, name: string): string => (textOf(source[name]) ?? '').trim()

function millisOf(text: string): number {
  const named = NAMED_MILLIS.get(text)
  if (named) return named
  const millis = numberOf(text)
  if (millis == null || millis <= 0) throw new ModFailure('the duration of a snackbar is short, long or milliseconds')
  return clamp(Math.trunc(millis), LEAST_MILLIS, MOST_MILLIS)
}

function toneOf(text: string): ModTone {
  const tone = TONES.find(one => one === (text.toLowerCase() || 'normal'))
  if (!tone) throw new ModFailure(`unknown snackbar tone: ${text}. It is ${TONES.join(', ')}`)
  return tone
}

export function readSnackbar(source: Fields, glyph: GlyphLookup): ModSnackbar {
  const text = wordsIn(source, 'text').slice(0, MAX_TEXT)
  if (!text) throw new ModFailure('a snackbar needs a text')
  return {
    text, icon: readIcon(source.icon, glyph), action: wordsIn(source, 'action').slice(0, MAX_ACTION) || null,
    millis: millisOf(wordsIn(source, 'duration')), tone: toneOf(wordsIn(source, 'tone')),
  }
}
