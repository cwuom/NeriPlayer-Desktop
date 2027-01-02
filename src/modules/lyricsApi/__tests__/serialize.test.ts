import { describe, expect, it } from 'vitest'
import { serializeLyrics } from '@/modules/lyricsApi/serialize'

const word = (startMs: number, durationMs: number, text: string) => ({ startMs, durationMs, text })

describe('lyrics handed to other apps', () => {
  it('writes line timed lyrics as plain LRC with the translation on its own row', () => {
    expect(serializeLyrics([
      { startMs: 1_000, text: '第一句', translation: 'First line' },
      { startMs: 65_432, text: '第二句' },
    ])).toBe('[00:01.000]第一句\n[00:01.000]First line\n[01:05.432]第二句')
  })

  it('keeps word timing and closes the row with the end of the last word', () => {
    expect(serializeLyrics([{
      startMs: 1_000, text: '第一句', translation: 'First',
      words: [word(1_000, 500, '第'), word(1_500, 400, '一'), word(1_900, 600, '句')],
    }])).toBe('[00:01.000]<00:01.000>第<00:01.500>一<00:01.900>句[00:02.500]\n[00:01.000]First')
  })

  it('keeps the spaces between words', () => {
    expect(serializeLyrics([{ startMs: 0, text: 'Hello world', words: [word(0, 100, 'Hello '), word(100, 100, 'world')] }]))
      .toBe('[00:00.000]<00:00.000>Hello <00:00.100>world[00:00.200]')
  })

  it('writes where a word ends when the singer pauses before the next one', () => {
    expect(serializeLyrics([{ startMs: 1_000, text: 'AB', words: [word(1_000, 100, 'A'), word(2_000, 500, 'B')] }]))
      .toBe('[00:01.000]<00:01.000>A<00:01.100><00:02.000>B[00:02.500]')
  })

  it('never writes marks that go back in time or end a word of unknown length', () => {
    expect(serializeLyrics([{ startMs: 1_000, text: 'AB', words: [word(1_000, 800, 'A'), word(1_500, 500, 'B')] }]))
      .toBe('[00:01.000]<00:01.000>A<00:01.500>B[00:02.000]')
    expect(serializeLyrics([{ startMs: 1_000, text: 'AB', words: [word(1_000, 0, 'A'), word(1_500, 500, 'B')] }]))
      .toBe('[00:01.000]<00:01.000>A<00:01.500>B[00:02.000]')
  })

  it('writes where a line without word timing ends when a pause follows', () => {
    expect(serializeLyrics([
      { startMs: 1_000, durationMs: 1_000, text: '字幕', translation: 'Cue', words: [] },
      { startMs: 20_000, durationMs: 2_000, text: '下一句', words: [] },
    ])).toBe('[00:01.000]<00:01.000>字幕[00:02.000]\n[00:01.000]Cue\n[00:20.000]<00:20.000>下一句[00:22.000]')
  })

  it('takes an empty row as the end of the line before it', () => {
    expect(serializeLyrics([
      { startMs: 1_000, durationMs: 2_000, text: 'A', words: [] }, { startMs: 3_000, durationMs: 7_000, text: '', words: [] },
      { startMs: 10_000, text: 'B', words: [] },
    ])).toBe('[00:01.000]<00:01.000>A[00:03.000]\n[00:10.000]B')
  })

  it('leaves lines that run into the next one as plain LRC', () => {
    expect(serializeLyrics([
      { startMs: 1_000, durationMs: 1_000, text: 'A', words: [] }, { startMs: 2_000, durationMs: 9_000, text: 'B', words: [] },
      { startMs: 3_000, text: 'C', words: [] },
    ])).toBe('[00:01.000]A\n[00:02.000]B\n[00:03.000]C')
  })

  it('ends a bilingual pair once and keeps its second row a translation', () => {
    expect(serializeLyrics([
      { startMs: 1_000, durationMs: 0, text: '第一句', words: [] }, { startMs: 1_000, durationMs: 2_000, text: 'First', words: [] },
      { startMs: 9_000, text: '第二句', words: [] },
    ])).toBe('[00:01.000]<00:01.000>第一句[00:03.000]\n[00:01.000]First\n[00:09.000]第二句')
  })

  it('keeps the two rows of a bilingual LRC file together', () => {
    expect(serializeLyrics([
      { startMs: 1_000, text: '第一句', words: [] }, { startMs: 1_000, text: 'First line', words: [] },
      { startMs: 5_000, text: '第二句', words: [] }, { startMs: 5_000, text: 'Second line', words: [] },
    ])).toBe('[00:01.000]第一句\n[00:01.000]First line\n[00:05.000]第二句\n[00:05.000]Second line')
  })

  it('does not let a simultaneous word timed voice pass for a translation', () => {
    expect(serializeLyrics([
      { startMs: 1_000, text: '主', words: [word(1_000, 500, '主')] }, { startMs: 1_000, text: '和', words: [word(1_000, 500, '和')] },
    ])).toBe('[00:01.000]<00:01.000>主[00:01.500]\n[00:01.001]<00:01.000>和[00:01.500]')
  })

  it('never turns lyric text into markup', () => {
    expect(serializeLyrics([{ startMs: 0, text: 'I <3\nyou [00:09.00]<00:01.000>', translation: '爱<你>' }]))
      .toBe('[00:00.000]I ＜3 you\n[00:00.000]爱＜你＞')
  })

  it('skips empty rows and survives broken times', () => {
    expect(serializeLyrics([{ startMs: 0, text: '  ' }, { startMs: Number.NaN, text: 'a' }, { startMs: -50, text: 'b' }]))
      .toBe('[00:00.000]a\n[00:00.001]b')
    expect(serializeLyrics([])).toBe('')
  })

  it('goes past an hour without wrapping the minutes', () => {
    expect(serializeLyrics([{ startMs: 6_000_000, text: '长' }])).toBe('[100:00.000]长')
  })
})
