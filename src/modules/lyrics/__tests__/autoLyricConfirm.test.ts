import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  autoLyricMatchTitle,
  confirmAutoLyricMatch,
  dismissAutoLyricMatch,
  isAutoLyricMatchHandled,
  isGuessedLyricSource,
} from '@/modules/lyrics/autoLyricConfirm'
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

  // 本次运行内的记录是模块级的，各用例用不同的曲目 ID 互不干扰
  const stored = () => JSON.parse(storage.getItem('neri:lyrics:auto-match-confirmed') ?? '[]') as string[]

  it('remembers confirmed tracks without duplicates', () => {
    expect(isAutoLyricMatchHandled('confirm:1')).toBe(false)
    confirmAutoLyricMatch('confirm:1')
    confirmAutoLyricMatch('confirm:2')
    confirmAutoLyricMatch('confirm:1')
    expect(isAutoLyricMatchHandled('confirm:1')).toBe(true)
    expect(isAutoLyricMatchHandled('confirm:3')).toBe(false)
    expect(stored()).toEqual(['confirm:2', 'confirm:1'])
  })

  it('keeps confirmations from earlier runs', () => {
    storage.setItem('neri:lyrics:auto-match-confirmed', JSON.stringify(['earlier:1']))
    expect(isAutoLyricMatchHandled('earlier:1')).toBe(true)
  })

  it('keeps only the most recent confirmations in storage', () => {
    for (let index = 0; index < 505; index++) confirmAutoLyricMatch(`cap:${index}`)
    expect(stored()).toHaveLength(500)
    expect(stored()[0]).toBe('cap:5')
    expect(stored().at(-1)).toBe('cap:504')
  })

  it('keeps a dismissal for the rest of the run without persisting it', () => {
    dismissAutoLyricMatch('dismiss:1')
    expect(isAutoLyricMatchHandled('dismiss:1')).toBe(true)
    expect(stored()).toEqual([])
  })

  it('treats corrupted or unavailable storage as nothing confirmed', () => {
    storage.setItem('neri:lyrics:auto-match-confirmed', '{broken')
    expect(isAutoLyricMatchHandled('broken:1')).toBe(false)
    vi.stubGlobal('localStorage', undefined)
    expect(isAutoLyricMatchHandled('broken:1')).toBe(false)
    expect(() => confirmAutoLyricMatch('broken:1')).not.toThrow()
    expect(isAutoLyricMatchHandled('broken:1')).toBe(true)
  })
})

describe('isGuessedLyricSource', () => {
  it('only treats searched lyrics as guesses', () => {
    for (const source of ['netease', 'qq', 'kugou', 'lrclib', 'amll_ttml', 'CLOUD_MUSIC', null]) {
      expect(isGuessedLyricSource(source)).toBe(true)
    }
    for (const source of ['local', 'LOCAL_EDIT', 'youtube', 'bilibili_cc']) {
      expect(isGuessedLyricSource(source)).toBe(false)
    }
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
