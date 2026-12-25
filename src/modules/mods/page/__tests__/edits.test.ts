import { describe, expect, it } from 'vitest'
import { PageEdits } from '../edits'
import { givenOf, isPicked, pagerIndex, pagerPage, shownOf, toggledChips, withValue } from '../values'
import type { ValueBlock } from '../model'
import { blockOf } from './readers'

const tabs = (value?: string) => blockOf({ type: 'tabs', id: 't', options: ['a', 'b', 'c'], ...(value ? { value } : {}) })
const shown = (block: unknown) => shownOf(block as ValueBlock)

describe('controls', () => {
  it('shows something even when the script gave no value', () => {
    expect([shownOf(tabs()), givenOf(tabs())]).toEqual(['a', null])
    expect(shownOf(blockOf({ type: 'slider', min: 3, max: 9 }))).toBe(3)
    expect(shownOf(blockOf({ type: 'switch' }))).toBe(false)
    expect(shownOf(blockOf({ type: 'select', options: ['x'] }))).toBeNull()
    expect(shownOf(withValue(blockOf({ type: 'input' }), 12))).toBe('12')
    expect(shownOf(withValue(blockOf({ type: 'slider', max: 4 }), 9))).toBe(4)
    expect(shownOf(withValue(blockOf({ type: 'switch' }), 'x'))).toBe(false)
  })

  it('toggles chips', () => {
    const one = blockOf({ type: 'chips', options: ['a', 'b'], value: 'a' })
    expect([toggledChips(one, one.options[0]), toggledChips(one, one.options[1])]).toEqual([null, 'b'])
    const many = blockOf({ type: 'chips', multiple: true, options: ['a', 'b'], value: ['a', 'a', null] })
    expect(isPicked(many, many.options[0])).toBe(true)
    expect([toggledChips(many, many.options[0]), toggledChips(many, many.options[1])]).toEqual([[], ['a', 'b']])
  })

  it('stays on the first page of a pager when the value is unknown', () => {
    const pager = blockOf({ type: 'pager', value: 'zz', pages: ['x', 'y'].map(id => ({ id, title: id })) })
    expect([pagerIndex(pager), pagerPage(pager)?.option.value, shownOf(withValue(pager, 'y'))]).toEqual([0, 'x', 'y'])
    expect(shownOf(blockOf({ type: 'pager' }))).toBeNull()
  })
})

describe('edits the script has not seen yet', () => {
  it('ignores the old value while the script is busy', () => {
    const edits = new PageEdits()
    const edit = edits.begin(tabs('a'), 'b')
    expect(shown(edits.kept(tabs('a')))).toBe('b')
    expect(edits.end(edit, true)).toBeUndefined()
    expect(edits.refused(edit)).toBe('a')
    expect(shown(edits.kept(tabs('a')))).toBe('a')
  })

  it('listens to a different value', () => {
    const edits = new PageEdits()
    const edit = edits.begin(tabs('a'), 'b')
    expect(shown(edits.kept(tabs('c')))).toBe('c')
    expect(edits.end(edit, false)).toBeUndefined()
  })

  it('keeps what the user chose when the script gives no value', () => {
    const edits = new PageEdits()
    const edit = edits.begin(tabs(), 'c')
    edits.end(edit, true)
    expect(shown(edits.kept(tabs()))).toBe('c')
    edits.forget('t')
    expect(shown(edits.kept(tabs()))).toBe('a')
  })

  it('goes back when the script failed', () => {
    const edits = new PageEdits()
    expect(edits.end(edits.begin(tabs('a'), 'b'), false)).toBe('a')
    const select = blockOf({ type: 'select', options: ['x'] })
    expect(edits.end(edits.begin(select, 'x'), false)).toBeNull()
  })

  it('knows every value of a row of edits', () => {
    const edits = new PageEdits()
    const first = edits.begin(tabs('a'), 'b')
    const second = edits.begin(tabs('b'), 'c')
    expect(shown(edits.kept(tabs('b')))).toBe('c')
    expect(edits.end(first, false)).toBeUndefined()
    expect(edits.end(second, false)).toBe('a')
  })

  it('lets go of a block that became something else', () => {
    const edits = new PageEdits()
    edits.begin(tabs('a'), 'b')
    const text = blockOf({ type: 'text', id: 't' })
    expect(edits.kept(text)).toBe(text)
    expect(shown(edits.kept(tabs('a')))).toBe('a')
  })
})
