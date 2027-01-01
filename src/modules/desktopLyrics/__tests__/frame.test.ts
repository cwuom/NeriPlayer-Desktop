import { describe, expect, it } from 'vitest'
import { FRAME_MAX_WORDS, FRAME_WORD_BYTES, buildDesktopLyricsFrame } from '../frame'
import { normalizeDesktopLyricsStyle } from '../style'
import type { LyricWord } from '@/types/track'

function frameWords(words: LyricWord[]) {
  return buildDesktopLyricsFrame({
    track: { id: 'netease:1', title: 'Song', artist: 'Artist' },
    lines: [{ startMs: 1000, durationMs: 4000, text: words.map(word => word.text).join(''), words }],
    positionMs: 1000, lyricOffsetMs: 0, isPlaying: true, rate: 1, now: 0, accent: null,
    style: normalizeDesktopLyricsStyle(null),
  }).lines[0].words
}

describe('words of a desktop lyrics frame', () => {
  it('keeps ordinary words as they are', () => {
    const words = [{ startMs: 1000, durationMs: 300, text: 'Hello ' }, { startMs: 1300, durationMs: 0, text: '' }]
    expect(frameWords(words)).toEqual(words)
  })

  it('splits a word that is too long instead of dropping its end', () => {
    const text = `${'前面没有时间的一大段文字😀'.repeat(8)}sung`
    const pieces = frameWords([{ startMs: 1000, durationMs: 2000, text }, { startMs: 3000, durationMs: 500, text: 'next' }])
    const long = pieces.slice(0, -1)
    expect(long.map(piece => piece.text).join('')).toBe(text)
    expect(pieces.every(piece => new TextEncoder().encode(piece.text).length <= FRAME_WORD_BYTES)).toBe(true)
    long.forEach((piece, index) => {
      const end = pieces[index + 1].startMs
      expect(piece.startMs + piece.durationMs).toBeCloseTo(end)
    })
    expect(pieces.at(-1)).toEqual({ startMs: 3000, durationMs: 500, text: 'next' })
  })

  it('never sends more words than the window accepts', () => {
    expect(frameWords([{ startMs: 1000, durationMs: 2000, text: 'a'.repeat(FRAME_MAX_WORDS * FRAME_WORD_BYTES * 2) }])).toHaveLength(FRAME_MAX_WORDS)
  })
})
