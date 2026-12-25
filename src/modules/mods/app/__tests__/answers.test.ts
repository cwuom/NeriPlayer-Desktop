import { describe, expect, it } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { editedText, isRefusal, listIn, rearranged, wordsOf } from '../answers'
import { keepAsWritten, originalOf, relabeled } from '../labels'

const items = ['a', 'b', 'c']
const shown = [{ id: '1', source: 'netease' }, { id: '1', source: 'bilibili', partId: '2' }, { id: '3', source: 'netease' }]

describe('answers of hooks', () => {
  it('reads a refusal only when it is said', () => {
    expect([false, { allow: false }, true, null, {}, { allow: 'false' }].map(isRefusal)).toEqual([true, true, false, false, false, false])
  })

  it('reads words given directly or in a field', () => {
    expect(wordsOf('  hi ', 'text', 10)).toBe('hi')
    expect(wordsOf({ text: 'a long text' }, 'text', 6)).toBe('a long')
    expect(wordsOf({ other: 'x' }, 'text', 6)).toBeNull()
    expect(wordsOf('   ', 'text', 6)).toBeNull()
  })

  it('takes a changed text only', () => {
    expect(editedText(' New ', 'Old')).toBe('New')
    expect(editedText('Old', 'Old')).toBeNull()
    expect(editedText('', 'Old')).toBeNull()
    expect(editedText({}, 'Old')).toBeNull()
  })

  it('picks and sorts what was given and nothing else', () => {
    expect(rearranged(items, shown, [{ id: '3' }, { id: '9' }, { id: '1', source: 'netease' }, { id: '3' }])).toEqual(['c', 'a'])
    expect(rearranged(items, shown, { items: ['3', '3'] })).toEqual(['c'])
    expect(rearranged(items, shown, [{ id: 1, partId: 2 }])).toEqual(['b'])
  })

  it('drops an id that two sources share', () => {
    const twins = [{ id: '1', source: 'netease' }, { id: '1', source: 'youtube' }]
    expect(rearranged(['a', 'b'], twins, [{ id: '1' }])).toEqual([])
    expect(rearranged(['a', 'b'], twins, [{ id: '1', source: 'youtube' }])).toEqual(['b'])
  })

  it('returns the same array when nothing changed', () => {
    expect(rearranged(items, shown, shown)).toBe(items)
    expect(rearranged(items, shown, 'nothing')).toBe(items)
    expect(rearranged(items, shown, shown, (item, value) => (value.id === '3' ? 'C' : item))).toEqual(['a', 'b', 'C'])
    expect(listIn({ songs: [1] }, 'songs')).toEqual([1])
    expect(listIn({}, 'songs')).toBeNull()
  })
})

describe('labels a mod changed', () => {
  const track: TrackInfo = { id: 'netease:1', title: 'Old', artist: 'A', album: '', durationMs: 0, coverUrl: 'c', audioUrl: '' }

  it('are taken back before a song is saved', () => {
    expect(originalOf(track)).toBe(track)
    const changed = relabeled(track, { title: 'New' })
    expect(changed).toMatchObject({ title: 'New', artist: 'A' })
    const again = relabeled(changed, { artist: 'B' })
    expect(originalOf(again)).toMatchObject({ title: 'Old', artist: 'A', coverUrl: 'c' })
    // 别处另外改过的名字不能顶掉
    expect(originalOf({ ...track, title: 'By the user' }).title).toBe('By the user')
    expect(relabeled(again, { title: 'Old', artist: 'A' })).toEqual(track)
  })

  it('are known for every copy of the song, however differently each one was changed', () => {
    const base = { ...track, id: 'netease:2' }
    const playing = relabeled(base, { title: 'While playing' })
    const listed = relabeled(base, { title: 'In a list' })
    expect([playing, listed].map(copy => originalOf(copy).title)).toEqual(['Old', 'Old'])
    // 正在放的那份改回去了，列表里的还是模组改的
    relabeled(playing, { title: 'Old' })
    expect([playing, listed].map(copy => originalOf(copy).title)).toEqual(['Old', 'Old'])
  })

  it('belong to the user once the user wrote them', () => {
    const base = { ...track, id: 'netease:3' }
    const changed = relabeled(base, { title: 'New' })
    const other = relabeled(base, { title: 'Other' })
    keepAsWritten(changed)
    expect(originalOf(changed)).toBe(changed)
    expect(originalOf(other).title).toBe('Old')
    const never = { ...track, id: 'netease:4' }
    keepAsWritten(never)
    expect(originalOf(never)).toBe(never)
  })
})
