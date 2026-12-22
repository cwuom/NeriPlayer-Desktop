import { describe, expect, it } from 'vitest'
import { lyricCopyText, readLyricCopyParts, writeLyricCopyParts } from '../lyricCopy'

const lines = [
  { text: '風が吹く', translation: '风在吹', roman: 'kaze ga fuku' },
  { text: 'La la la', translation: '', roman: '' },
]

describe('lyricCopyText', () => {
  it('keeps each line together in a fixed order and skips what a line lacks', () => {
    expect(lyricCopyText(lines, new Set(['roman', 'translation', 'text']))).toBe('風が吹く\n风在吹\nkaze ga fuku\nLa la la')
    expect(lyricCopyText(lines, new Set(['text']))).toBe('風が吹く\nLa la la')
    expect(lyricCopyText(lines, new Set(['translation']))).toBe('风在吹')
  })
})

describe('remembered copy parts', () => {
  it('starts with the original and restores the last choice', () => {
    const saved = new Map<string, string>()
    const storage = { getItem: (key: string) => saved.get(key) ?? null, setItem: (key: string, value: string) => void saved.set(key, value) }
    expect([...readLyricCopyParts(storage)]).toEqual(['text'])
    writeLyricCopyParts(new Set(['translation', 'text']), storage)
    expect([...readLyricCopyParts(storage)]).toEqual(['text', 'translation'])
  })

  it('falls back to the original when storage is unusable or holds something else', () => {
    const broken = { getItem: () => { throw new Error('denied') }, setItem: () => { throw new Error('denied') } }
    expect([...readLyricCopyParts(broken)]).toEqual(['text'])
    expect(() => writeLyricCopyParts(new Set(['text']), broken)).not.toThrow()
    expect([...readLyricCopyParts({ getItem: () => 'poster' })]).toEqual(['text'])
  })
})
