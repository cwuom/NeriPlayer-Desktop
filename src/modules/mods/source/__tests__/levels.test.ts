import { describe, expect, it } from 'vitest'
import type { ModSourceSpec } from '../../types'
import { commonLevel, levelCandidates, levelOptions, levelsOf, otherLevelKeys, preferredQuality } from '../levels'

const source = (qualities: string[], levels: { id: string, title: string, like?: string }[] = []) =>
  ({ name: '源', methods: [], qualities, levels: levels.map(level => ({ detail: '', like: '', ...level })) }) as unknown as ModSourceSpec

const keys = (levels: { key: string }[]) => levels.map(level => level.key)

describe('source levels', () => {
  it('orders common levels and skips unknown ones without a name', () => {
    expect(keys(levelsOf(source(['lossless', 'standard', 'odd', 'high'])))).toEqual(['standard', 'exhigh', 'lossless'])
    expect(levelsOf(null)).toEqual([])
  })

  it('steps down from the wanted level', () => {
    const levels = levelsOf(source(['standard', 'high', 'lossless']))
    expect(keys(levelCandidates(levels, 'hires'))).toEqual(['lossless', 'exhigh', 'standard'])
    expect(keys(levelCandidates(levels, 'standard'))).toEqual(['standard'])
    expect(keys(levelCandidates(levelsOf(source(['lossless'])), 'standard'))).toEqual(['lossless'])
    expect(keys(levelCandidates([], 'exhigh'))).toEqual(['exhigh'])
  })

  it('keeps the order a mod wrote for its own levels', () => {
    const levels = levelsOf(source(['standard', 'master', 'live'], [{ id: 'master', title: '母带', like: 'hires' }, { id: 'live', title: '现场' }]))
    expect(keys(levels)).toEqual(['standard', 'mod:master', 'mod:live'])
    expect(levels[2].like.id).toBe('hires')
    expect(keys(levelCandidates(levels, 'mod:master'))).toEqual(['mod:master', 'standard'])
    expect(keys(levelCandidates(levels, 'mod:gone'))).toEqual(['standard'])
    expect(keys(levelCandidates(levels, 'hires'))).toEqual(['mod:master', 'standard'])
  })

  it('looks for cached files below first, then above', () => {
    const levels = levelsOf(source(['standard', 'high', 'lossless']))
    expect(otherLevelKeys(levels, 'exhigh')).toEqual(['standard', 'lossless', 'hires'])
  })

  it('always offers the level in use', () => {
    const levels = levelsOf(source(['standard', 'high']))
    expect(keys(levelOptions(levels, new Set(['standard']), levels[1]))).toEqual(['standard', 'exhigh'])
    expect(keys(levelOptions(levels, new Set(['standard']), commonLevel(preferredQuality('hires'))))).toEqual(['standard'])
  })
})
