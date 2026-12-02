import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { autoLyricMatchTitle, confirmAutoLyricMatch, isAutoLyricMatchConfirmed } from '@/modules/lyrics/autoLyricConfirm'
import { lyricMatchTitle } from '@/modules/lyrics/lyricMatch'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'

describe('autoLyricMatchTitle', () => {
  const bili = { id: 'bilibili:BV1xx:1', title: '【洛天依】《夜航星》翻唱' }

  it('asks about lyrics that were found through the quoted song name', () => {
    expect(autoLyricMatchTitle(bili, 'bilibili')).toBe('夜航星')
    expect(autoLyricMatchTitle({ id: 'local:1', title: '《赤伶》 live' }, null)).toBe('赤伶')
  })

  it('stays quiet for platform tracks, plain titles and missing tracks', () => {
    expect(autoLyricMatchTitle({ id: 'netease:1', title: '《红楼梦》序曲' }, 'netease')).toBeNull()
    expect(autoLyricMatchTitle({ id: 'qq:1', title: '《红楼梦》序曲' }, 'qq')).toBeNull()
    expect(autoLyricMatchTitle({ id: 'bilibili:BV2', title: 'Lemon 翻唱' }, 'bilibili')).toBeNull()
    expect(autoLyricMatchTitle(null, 'bilibili')).toBeNull()
  })
})

describe('auto lyric match confirmations', () => {
  let storage: MemoryStorage

  beforeEach(() => {
    storage = new MemoryStorage()
    vi.stubGlobal('localStorage', storage)
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('remembers confirmed tracks without duplicates', () => {
    expect(isAutoLyricMatchConfirmed('bilibili:1')).toBe(false)
    confirmAutoLyricMatch('bilibili:1')
    confirmAutoLyricMatch('bilibili:2')
    confirmAutoLyricMatch('bilibili:1')
    expect(isAutoLyricMatchConfirmed('bilibili:1')).toBe(true)
    expect(isAutoLyricMatchConfirmed('bilibili:3')).toBe(false)
    expect(JSON.parse(storage.getItem('neri:lyrics:auto-match-confirmed')!)).toEqual(['bilibili:2', 'bilibili:1'])
  })

  it('keeps only the most recent confirmations', () => {
    for (let index = 0; index < 505; index++) confirmAutoLyricMatch(`bilibili:${index}`)
    expect(isAutoLyricMatchConfirmed('bilibili:4')).toBe(false)
    expect(isAutoLyricMatchConfirmed('bilibili:5')).toBe(true)
    expect(isAutoLyricMatchConfirmed('bilibili:504')).toBe(true)
  })

  it('treats corrupted or unavailable storage as nothing confirmed', () => {
    storage.setItem('neri:lyrics:auto-match-confirmed', '{broken')
    expect(isAutoLyricMatchConfirmed('bilibili:1')).toBe(false)
    vi.stubGlobal('localStorage', undefined)
    expect(isAutoLyricMatchConfirmed('bilibili:1')).toBe(false)
    expect(() => confirmAutoLyricMatch('bilibili:1')).not.toThrow()
  })
})

describe('lyricMatchTitle', () => {
  it('scores manual matches against the quoted song name instead of the whole video title', () => {
    expect(lyricMatchTitle('【洛天依】《夜航星》翻唱', 'bilibili')).toBe('夜航星')
    expect(lyricMatchTitle('Lemon', 'youtube')).toBe('Lemon')
  })

  it('keeps platform titles as they are', () => {
    expect(lyricMatchTitle('《红楼梦》序曲', 'netease')).toBe('《红楼梦》序曲')
    expect(lyricMatchTitle('《红楼梦》序曲', 'qq')).toBe('《红楼梦》序曲')
  })
})
