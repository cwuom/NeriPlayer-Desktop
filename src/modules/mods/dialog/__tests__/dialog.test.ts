import { describe, expect, it } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import type { Fields } from '../../read'
import { drawn } from '../../page/__tests__/readers'
import { readConsent } from '../consent'
import {
  answerOf, canPick, canPickAll, choicesOf, dialogRows, isComplete, isSearchable, needsButton, newForm, pickedAll, pickedCount, toggled,
} from '../form'
import { readDialog, readProgress, readStep, type DialogHost } from '../reader'
import { readSnackbar } from '../snackbar'

const glyph = (name: string) => (name === 'Star' ? drawn('M1 1h2') : null)
const host: DialogHost = { glyph, picture: url => (url.startsWith('https://ok.example/') ? url : '') }
const read = (source: Fields, pages = true) => readDialog({ title: 'T', ...source }, host, pages)
const failing = (source: Fields) => {
  try {
    read(source)
    return ''
  } catch (error) {
    return (error as Error).message
  }
}
const choice = (more: Fields = {}) => ({ type: 'choice', key: 'k', title: 'Pick', options: [{ title: 'a' }, { title: 'b', value: 2 }], ...more })

describe('reading a dialog', () => {
  it('fills in what is missing', () => {
    expect(read({})).toEqual({
      title: 'T', message: '', items: [], fields: [], confirm: '', cancel: '', sheet: false, icon: null, image: null, buttons: [], page: null,
    })
    expect(read({ style: 'sheet', icon: 'mod', page: { page: 'dialog#1' }, confirm: 'x'.repeat(30) }))
      .toMatchObject({ sheet: true, icon: 'own', page: { page: 'dialog#1' }, confirm: 'x'.repeat(20) })
  })

  it('gives back the words of the mod, not the shortened ones', () => {
    const long = 'y'.repeat(150)
    expect(read({ items: [{ title: long }, { title: 'b', value: { id: 1 } }] }).items.map(item => [item.title.length, item.answer]))
      .toEqual([[100, long], [1, { id: 1 }]])
  })

  it('says what is wrong', () => {
    expect([
      { title: ' ' }, { items: 'a' }, { items: [{}] }, { items: [{ title: 'a', type: 'x' }] }, { items: Array.from({ length: 501 }, () => ({ title: 'a' })) },
      { fields: [1] }, { fields: [{ type: 'x' }] }, { fields: [{ type: 'switch', key: '1', title: 'a' }] }, { fields: [{ type: 'select', key: 'a', title: 'a' }] },
      { fields: [{ type: 'slider', key: 'a', title: 'a', min: 2 }] }, { fields: [choice(), choice()] }, { fields: [choice({ options: [] })] },
      { fields: [choice({ min: 1.5 })] }, { fields: [choice({ multiple: 'maybe' })] }, { fields: [choice({ multiple: true, default: 'a' })] },
      { fields: [choice({ key: '' })] }, { buttons: [1, 2, 3].map(title => ({ title })) }, { buttons: [{ title: 'a', tone: 'toString' }] },
      { style: 'x' }, { icon: 'Nope' }, { icon: '%%' }, { icon: { layers: [] } }, { image: {} }, { image: 'https://bad.example/a.png' },
      { image: { url: 'https://ok.example/a.png', shape: 'x' } },
    ].map(failing)).toEqual([
      'a dialog needs a title', 'items of a dialog is a list', 'every item of a dialog needs a title', 'unknown item type: x. It is heading or left out',
      'a dialog holds up to 500 items and 20 fields', 'a field of a dialog is an object with key, type and title',
      'unknown field type: x. It is switch, select, slider, text, choice or heading', 'invalid dialog field: 1', 'invalid dialog field: a',
      'invalid dialog field: a', 'two fields of a dialog have the same key', 'the choice k needs options, and min and max within their number',
      'min is a whole number', 'multiple is true or false', 'the default of a choice with multiple is a list', 'invalid dialog field: ',
      'a dialog holds up to 2 buttons besides the cancel button, use items for more', 'unknown button tone: toString. It is normal or danger',
      'unknown dialog style: x. It is dialog or sheet', 'unknown icon: Nope. The names are in the guide', 'an icon of the dialog cannot be drawn',
      'an icon of the dialog cannot be drawn', 'an image needs a url', 'this image is not on a site the mod may connect to: https://bad.example/a.png',
      'unknown image shape: x. It is wide or square',
    ])
    expect(() => read({ page: { page: 'p' } }, false)).toThrow('a dialog with blocks needs the permission ui.page')
  })

  it('draws icons by name or path', () => {
    expect(read({ icon: 'Star', items: [{ title: 'a', icon: 'M2 2h3' }] })).toMatchObject({ icon: drawn('M1 1h2'), items: [{ icon: { layers: [{ path: 'M2 2h3' }] } }] })
  })
})

describe('filling in a dialog', () => {
  const fields = [
    { type: 'switch', key: 'on', title: 'On' }, { type: 'slider', key: 'size', title: 'Size', min: 1, max: 4, default: 9 },
    { type: 'select', key: 'color', title: 'Color', options: ['red', { value: 'blue' }] }, { type: 'text', key: 'name', title: 'Name', default: 'me' },
    { type: 'heading', title: 'More' }, choice({ default: 2 }), choice({ key: 'many', multiple: true, max: 1, default: ['a', 'a', 'gone'] }),
  ]

  it('answers with every value', () => {
    const dialog = read({ fields })
    const form = newForm(dialog)
    expect(answerOf(dialog, form, { block: 1 }, null)).toEqual({ block: 1, on: false, size: 1, color: 'red', name: 'me', k: 2, many: ['a'] })
    expect(answerOf(dialog, form, {}, { title: 'x', answer: 'x', danger: false })).toMatchObject({ button: 'x', values: { on: false } })
  })

  it('starts with what the mod wrote, as long as it fits', () => {
    const start = (field: Fields) => {
      const dialog = read({ fields: [{ key: 'v', title: 'V', ...field }] })
      return (answerOf(dialog, newForm(dialog), {}, null) as { v: unknown }).v
    }
    expect([start({ type: 'switch', default: true }), start({ type: 'switch', default: 'true' }), start({ type: 'text' })]).toEqual([true, false, ''])
    const slider = (min: number, given: unknown) => start({ type: 'slider', min, max: 10, default: given })
    expect([slider(0, 4), slider(0, '4'), slider(2, 1), slider(2, 11)]).toEqual([4, 0, 2, 2])
    expect([start({ type: 'select', options: ['a', 'b'], default: 'b' }), start({ type: 'select', options: ['a', 'b'] })]).toEqual(['b', 'a'])
  })

  it('answers without values', () => {
    const plain = read({})
    expect(answerOf(plain, newForm(plain), {}, null)).toBe(true)
    expect(answerOf(plain, newForm(plain), {}, { title: 'x', answer: 7, danger: false })).toBe(7)
  })

  it('counts what is chosen', () => {
    const dialog = read({ fields: [choice(), choice({ key: 'many', multiple: true, min: 1, max: 1 })] })
    const [one, many] = choicesOf(dialog)
    let form = newForm(dialog)
    expect(isComplete(dialog, form)).toBe(false)
    form = toggled(toggled(form, one, 0), one, 1)
    form = toggled(form, many, 1)
    expect([isComplete(dialog, form), canPick(form, many, 0), canPick(form, many, 1), pickedCount(form, one)]).toEqual([true, false, true, 1])
    expect(answerOf(dialog, form, {}, null)).toEqual({ k: 2, many: [2] })
    expect(pickedCount(toggled(form, many, 1), many)).toBe(0)
  })

  it('selects all that are shown', () => {
    const [many] = choicesOf(read({ fields: [choice({ multiple: true })] }))
    const form = newForm(read({ fields: [choice({ multiple: true })] }))
    expect(canPickAll(many, [0, 1])).toBe(true)
    const all = pickedAll(form, many, [1, 0], true)
    expect([pickedCount(all, many), pickedCount(pickedAll(all, many, [0], false), many)]).toEqual([2, 1])
  })

  it('answers with one tap on a list', () => {
    const list = read({ items: [{ title: 'Group', type: 'heading' }, { title: 'a' }] })
    expect([needsButton(list), needsButton({ ...list, buttons: [{ title: 'x', answer: 'x', danger: false }] }), needsButton(read({}))]).toEqual([false, true, true])
  })

  it('finds rows and keeps the headings above them', () => {
    const dialog = read({ items: [{ title: 'first' }, { title: 'A', type: 'heading' }, { title: 'one' }, { title: 'two' }, { title: 'B', type: 'heading' }, { title: 'Three', detail: 'one more' }] })
    const shown = (query: string) => dialogRows(dialog, query).map(row => (row.kind === 'option' ? row.item.title : row.kind === 'heading' ? `# ${row.title}` : ''))
    expect(shown('')).toEqual(['first', '# A', 'one', 'two', '# B', 'Three'])
    expect(shown(' ONE ')).toEqual(['# A', 'one', '# B', 'Three'])
    expect(isSearchable(dialog)).toBe(false)
    expect(isSearchable(read({ fields: [choice({ options: Array.from({ length: 13 }, (_, index) => ({ title: index })) })] }))).toBe(true)
  })

  it('joins controls that follow each other', () => {
    expect(dialogRows(read({ fields }), '').map(row => ('first' in row ? [row.kind, row.first, row.last] : [row.kind]))).toEqual([
      ['control', true, false], ['control', false, false], ['control', false, false], ['control', false, true], ['heading'],
      ['title'], ['option', true, false], ['option', false, true], ['title'], ['option', true, false], ['option', false, true],
    ])
    expect(dialogRows(read({ fields }), 'b').map(row => row.key)).toEqual(['title:k', 'option:k:1', 'title:many', 'option:many:1'])
  })
})

describe('progress', () => {
  it('changes only what is given', () => {
    const first = readProgress({ title: 'T', value: 0.5, message: 'm' }, host).first
    expect(readStep(first, { value: 1.0005 })).toEqual({ value: 1, message: 'm' })
    expect(readStep(first, { value: null, message: 'n' })).toEqual({ value: null, message: 'n' })
    expect(() => readStep(first, { value: 2 })).toThrow('progress goes from 0 to 1')
  })
})

describe('snackbars', () => {
  it('reads and clamps', () => {
    expect(readSnackbar({ text: ' hi ' }, glyph)).toEqual({ text: 'hi', icon: null, action: null, millis: 4_000, tone: 'normal' })
    expect(readSnackbar({ text: 'x', action: 'Undo', duration: 99_999, tone: 'Error' }, glyph)).toMatchObject({ action: 'Undo', millis: 15_000, tone: 'error' })
    expect(readSnackbar({ text: 'x', duration: 'long' }, glyph).millis).toBe(8_000)
    expect(() => readSnackbar({ text: ' ' }, glyph)).toThrow('a snackbar needs a text')
    expect(() => readSnackbar({ text: 'x', duration: 'soon' }, glyph)).toThrow('short, long or milliseconds')
    expect(() => readSnackbar({ text: 'x', tone: 'loud' }, glyph)).toThrow('unknown snackbar tone: loud')
  })
})

describe('consent', () => {
  const setting = { key: 'extra', type: 'switch' as const, title: 'Extra', description: 'More', options: [], min: 0, max: 1, step: 0 }
  const mod = modOf({})
  const withSetting = { ...mod, manifest: { ...mod.manifest, settings: [setting] } }

  it('knows what is asked for', () => {
    expect(readConsent(mod, { permission: 'ui.bar', reason: 'why', canMute: true })).toMatchObject({ wish: { permission: 'ui.bar' }, reason: 'why', canMute: true })
    expect(readConsent(withSetting, { setting: 'extra' })).toMatchObject({ wish: { permission: null, title: 'Extra' }, canMute: false })
    expect(readConsent(withSetting, { setting })).toMatchObject({ wish: { description: 'More' } })
    expect([readConsent(mod, { permission: 'root' }), readConsent(mod, { setting: 'none' }), readConsent(null, { permission: 'ui.bar' })]).toEqual([null, null, null])
  })
})
