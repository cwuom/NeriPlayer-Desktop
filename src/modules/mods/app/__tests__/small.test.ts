import { describe, expect, it } from 'vitest'
import { needFlag, needNumber, needPlatformId, needText, needTitle, oneOf, pageAnswer, pageOf } from '../input'
import { lineAt, lineReport, lyricTexts } from '../lyrics'
import { VolumeGate, roundedVolume } from '../volume'

const line = (startMs: number, text: string, more = {}) => ({ startMs, durationMs: 1_000, words: [], text, ...more })

describe('reading what a script gave', () => {
  it('says what is missing', () => {
    expect(needText({ id: 5 }, 'id')).toBe('5')
    expect(needFlag({ on: true }, 'on')).toBe(true)
    expect(needNumber({ at: '12' }, 'at')).toBe(12)
    expect(() => needText({}, 'id')).toThrow('missing argument: id')
    expect(() => needFlag({ on: 'yes' }, 'on')).toThrow('missing argument: on')
    expect(() => needNumber({ at: 'x' }, 'at')).toThrow('missing argument: at')
    expect(needTitle({ title: ' My list ' }, 4, 'no title')).toBe('My l')
    expect(() => needTitle({ title: '  ' }, 4, 'no title')).toThrow('no title')
    expect(() => needPlatformId({ id: '../x' })).toThrow('that id did not come from the app')
    expect(() => oneOf('x', ['a', 'b'], 'kind')).toThrow('unknown kind: x, use one of a, b')
  })

  it('gives one page at a time', () => {
    expect(pageOf({})).toEqual({ after: 0, limit: 100 })
    expect(() => pageOf({ limit: 501 })).toThrow('limit must be a whole number from 1 to 500')
    expect(pageAnswer([1, 2, 3], { after: 0, limit: 2 }, item => item * 2)).toEqual({ items: [2, 4], next: 2 })
    expect(pageAnswer([1, 2, 3], { after: 2, limit: 2 }, item => item)).toEqual({ items: [3], next: null })
  })
})

describe('volume changes', () => {
  it('lets a mod go down freely and up slowly', () => {
    let now = 0
    const gate = new VolumeGate(() => now)
    expect(gate.next('a', 0.8, 0.1)).toBe(0.1)
    expect(roundedVolume(gate.next('a', 0.1, 1))).toBe(0.2)
    expect(gate.next('b', 0.2, 1)).toBe(0.2)
    now = 1_000
    expect(roundedVolume(gate.next('b', 0.2, 0.25))).toBe(0.25)
    expect(() => gate.next('b', 0.2, 1.1)).toThrow('between 0 and 1')
    expect(() => gate.next('b', 0.2, Number.NaN)).toThrow('between 0 and 1')
    now = 5_000
    for (let index = 0; index < 10; index++) gate.next('c', 1, 0.5)
    expect(() => gate.next('c', 1, 0.5)).toThrow('too often')
  })
})

describe('lyrics for mods', () => {
  const lines = [
    line(1_500, 'one', { translation: '一', words: [{ startMs: 1_500, durationMs: 200, text: 'one' }] }), line(61_000, 'two', { durationMs: 0 }), line(70_000, ''),
  ]

  it('writes them as text with times', () => {
    expect(lyricTexts(lines)).toEqual({ lyric: '[00:01.500]one\n[01:01.000]two', translated: '[00:01.500]一', romanized: null })
  })

  it('finds the line being sung', () => {
    expect([0, 1_500, 60_999, 61_000, 99_000].map(at => lineAt(lines, at))).toEqual([-1, 0, 0, 1, 2])
    expect(lineAt([], 5)).toBe(-1)
  })

  it('moves the times into the song', () => {
    expect(lineReport(lines, 0, 500)).toEqual({
      index: 0, text: 'one', translation: '一', startMs: 1_000, endMs: 2_000, words: [{ text: 'one', startMs: 1_000, endMs: 1_200 }],
    })
    expect(lineReport(lines, 1, 0)).toMatchObject({ startMs: 61_000, endMs: 70_000, translation: null })
    expect(lineReport(lines, -1, 0)).toMatchObject({ index: -1, words: [] })
  })
})
