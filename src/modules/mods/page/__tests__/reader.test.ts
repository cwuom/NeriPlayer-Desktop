import { describe, expect, it } from 'vitest'
import { targetOf } from '../reader'
import { blockOf, drawn, readerOf } from './readers'

const icon = (path: string) => ({ layers: [{ path }] })

describe('reading a page', () => {
  it('skips what it does not know and keeps the rest', () => {
    const { reader, notes } = readerOf()
    const blocks = reader.blocks([{ type: 'text', text: 'a' }, { type: 'hologram' }, 'loose text', null, { type: 'divider' }])
    expect(blocks.map(block => block.type)).toEqual(['text', 'divider'])
    expect(notes).toEqual(["there is no block type 'hologram' in this version, it was skipped"])
  })

  it('does not find a kind on the prototype', () => {
    expect(readerOf().reader.blocks([{ type: 'constructor' }, { type: '__proto__' }])).toEqual([])
  })

  it('stops at 200 blocks', () => {
    const { reader, notes } = readerOf()
    expect(reader.blocks(Array.from({ length: 205 }, () => ({ type: 'divider' })))).toHaveLength(200)
    expect(notes[0]).toContain('only the first 200 blocks of 205')
  })

  it('gives every block its own key', () => {
    const keys = readerOf().reader.blocks([
      { type: 'text' }, { type: 'divider' }, { type: 'text' }, { type: 'text', id: 'mine' }, { type: 'text', id: 'mine' }, { type: 'text', id: 'x'.repeat(101) },
    ]).map(block => block.key)
    expect(keys).toEqual(['text#0', 'divider#0', 'text#1', 'mine', 'text#2', 'text#3'])
  })

  it('reads numbers and booleans as words', () => {
    expect(blockOf({ type: 'stats', items: [{ title: 'Songs', value: 12 }] }).items[0].value).toBe('12')
    expect(blockOf({ type: 'heading', text: 'x'.repeat(600) }).text).toHaveLength(512)
  })
})

describe('changing a block', () => {
  it('keeps what is not mentioned and clears what is null', () => {
    const { reader } = readerOf()
    const before = blockOf({ type: 'switch', id: 'on', title: 'Title', detail: 'More', value: true, enabled: false, onChange: { '@': 4 } })
    const after = reader.change(before, { detail: null, value: 'false', enabled: null })
    expect(after).toMatchObject({ key: 'on', title: 'Title', detail: '', value: false, enabled: true, onChange: 4 })
  })

  it('changes only the given parts of a style', () => {
    const { reader } = readerOf()
    const before = blockOf({ type: 'view', style: { padding: [4, 8], corner: 'full', color: 'primary' } })
    const after = reader.change(before, { style: { alpha: 0.5, color: null } })
    expect(after).toMatchObject({ style: { padding: { top: 4, right: 8, bottom: 4, left: 8 }, corners: [1000, 1000, 1000, 1000], color: null, alpha: 0.5 } })
    expect(reader.change(after, { style: null })).toMatchObject({ style: { corners: [], alpha: 1 } })
  })

  it('appends a page with keys that do not repeat', () => {
    const { reader } = readerOf()
    const list = blockOf({ type: 'list', items: ['a', { id: 'b', title: 'b' }], more: { '@': 7 } })
    expect(list.paging).toEqual({ run: 7, next: 2, failed: false })
    const longer = reader.append(list, ['c', { id: 'b', title: 'again' }], null)
    expect(longer.type === 'list' && longer.items.map(row => row.key)).toEqual(['row#0', 'b', 'row#2', 'row#3'])
    expect(longer.paging).toBeNull()
  })
})

describe('actions and pictures', () => {
  it('reads where a tap goes', () => {
    const rows = blockOf({
      type: 'list', items: [
        { title: 'a', onClick: { '@': 3 } }, { title: 'b', open: 'about' }, { title: 'c', open: { playlist: { id: 1, title: 't', secret: 'x' } } },
        { title: 'd', open: {} }, { title: 'e', onClick: 'not a function' },
      ],
    }).items
    expect(rows.map(row => row.action?.run ?? null)).toEqual([3, null, null, null, null])
    expect(rows[1].action?.open).toMatchObject({ page: 'about', params: {} })
    expect(rows[2].action?.open?.playlist).toEqual({ id: 1, title: 't' })
    expect(rows[3].action).toBeNull()
    expect(rows[4].action).toBeNull()
  })

  it('refuses a target whose params are too long', () => {
    expect(targetOf({ page: 'a', params: { text: 'x'.repeat(8_001) } })).toBeNull()
    expect(targetOf({ params: {} })).toBeNull()
  })

  it('opens the playlist of a playlists block unless it says otherwise', () => {
    const covers = blockOf({ type: 'playlists', items: [{ id: 5, title: 'p', description: 'text', songCount: 3 }, { id: 6, title: 'q', open: 'own' }] })
    expect(covers.items[0]).toMatchObject({ detail: 'text', count: 3, action: { open: { playlist: { id: 5, title: 'p' } } } })
    expect(covers.items[1].action?.open).toMatchObject({ page: 'own', playlist: null })
  })

  it('leaves out pictures of other sites and says so', () => {
    const { reader, notes } = readerOf()
    const [good, packed, bad] = reader.blocks(['https://ok.example/a.png', 'cover.png', 'https://bad.example/a.png'].map(url => ({ type: 'image', url })))
    expect([good, packed, bad].map(block => block.type === 'image' && block.url)).toEqual(['ok:https://ok.example/a.png', 'ok:cover.png', null])
    expect(notes[0]).toContain('https://bad.example/a.png')
  })

  it('draws built-in icons by name', () => {
    const { reader, notes } = readerOf()
    const read = (value: unknown) => reader.blocks([{ type: 'icon', icon: value }])[0]
    expect(read(icon('Star'))).toMatchObject({ icon: drawn('M1 1h2') })
    expect(read(icon('M2 2h3'))).toMatchObject({ icon: { layers: [{ path: 'M2 2h3', alpha: 1 }] } })
    expect(read(icon('Nothing'))).toMatchObject({ icon: null })
    expect(read('Star')).toMatchObject({ icon: null })
    expect(notes).toEqual(['there is no icon called Nothing, the names are in the guide'])
  })

  it('draws layers of its own, within limits', () => {
    const { reader } = readerOf()
    const read = (...layers: unknown[]) => reader.blocks([{ type: 'icon', icon: { layers } }])[0]
    expect(read({ path: 'M1 1h2', color: 'primary', stroke: 99, alpha: 2, x: -99, y: 4, scale: 9, rotate: 370, evenOdd: true })).toMatchObject({
      icon: { layers: [{ path: 'M1 1h2', color: 'primary', stroke: 24, alpha: 1, x: -48, y: 4, scale: 8, rotate: 10, evenOdd: true }] },
    })
    for (const wrong of [{ path: '' }, { path: 5 }, 'M1 1h2', { path: 'M'.repeat(100_000) }]) expect(read({ path: 'M1 1h2' }, wrong)).toMatchObject({ icon: null })
  })

  it('reads one button as a swipe to the left', () => {
    const [plain, both, none] = blockOf({
      type: 'list', items: [
        { title: 'a', swipe: { title: 'Delete', onClick: { '@': 1 } } }, { title: 'b', swipe: { start: { title: 'Like' } } }, { title: 'c', swipe: { title: 'x' } },
      ],
    }).items
    expect(plain.swipe).toMatchObject({ start: null, end: { title: 'Delete' } })
    expect(both.swipe).toMatchObject({ start: { title: 'Like' }, end: null })
    expect(none.swipe).toBeNull()
  })
})

describe('nested blocks', () => {
  it('counts keys from the block they are in', () => {
    const grid = blockOf({ type: 'grid', id: 'g', items: ['text', false, null, [{ type: 'icon' }, 'more']] })
    expect(grid.inside.map(block => block.key)).toEqual(['g/text#0', 'g/icon#0', 'g/text#1'])
  })

  it('stops at eight levels', () => {
    const { reader, notes } = readerOf()
    const deep = (level: number): unknown => (level ? { type: 'view', items: [deep(level - 1)] } : 'end')
    reader.blocks([deep(12)])
    expect(notes[0]).toContain('nested up to 8 levels')
  })

  it('names the pages of a pager by id or by position', () => {
    const pager = blockOf({ type: 'pager', id: 'p', pages: [{ id: 'x', title: 'X', blocks: ['one'] }, { title: 'Y' }, { id: 'x', title: 'again' }] })
    expect(pager.pages.map(page => [page.key, page.option.value, page.option.title])).toEqual([['p/x', 'x', 'X'], ['p/1', '1', 'Y']])
    expect(pager.pages[0].blocks[0].key).toBe('p/x/text#0')
  })
})

describe('controls and figures', () => {
  it('straightens out a slider', () => {
    expect(blockOf({ type: 'slider', min: 5, max: 2, value: 90 })).toMatchObject({ min: 5, max: 6, value: 6 })
  })

  it('reads options once per value', () => {
    const tabs = blockOf({ type: 'tabs', options: ['a', { value: 'a', title: 'again' }, { value: 2 }, {}] })
    expect(tabs.options.map(option => [option.value, option.title])).toEqual([['a', 'a'], [2, '2']])
  })

  it('knows the kinds of inputs', () => {
    expect(blockOf({ type: 'search' }).kind).toBe('search')
    expect(blockOf({ type: 'input', kind: 'PASSWORD' }).kind).toBe('password')
    expect(blockOf({ type: 'input', kind: 'other' }).kind).toBe('text')
  })

  it('reads a chart', () => {
    const chart = blockOf({ type: 'chart', kind: 'area', height: 9_000, series: [{ title: 'a', values: [1, 'x', 3] }], items: [{ title: 's', value: -4 }] })
    expect(chart).toMatchObject({ kind: 'area', height: 480, legend: true })
    expect(chart.series[0].values).toEqual([1, 0, 3])
    expect(chart.slices[0].value).toBe(0)
  })

  it('clamps rows', () => {
    expect(blockOf({ type: 'songs', rows: 9 }).rows).toBe(5)
    expect(blockOf({ type: 'covers', rows: 0 }).rows).toBe(1)
  })

  it('says how many songs were not recognized', () => {
    const { reader, notes } = readerOf()
    expect(reader.blocks([{ type: 'songs', items: [{ id: 1, title: 'a' }, { id: 2 }] }])[0]).toMatchObject({ items: [{ id: '1' }] })
    expect(notes[0]).toMatch(/^1 songs were not recognized/)
  })
})

describe('text', () => {
  it('takes a name or a box as its style', () => {
    expect(blockOf({ type: 'text', text: 'a', style: 'caption' }).style).toBe('caption')
    expect(blockOf({ type: 'text', text: 'a', style: { text: 'title', padding: 3 } })).toMatchObject({ style: 'title', box: { padding: { top: 3 } } })
  })

  it('reads markdown again when only the text changes', () => {
    const { reader } = readerOf()
    const before = blockOf({ type: 'text', markdown: true, text: '**a**' })
    expect(before.rich[0].spans[0]).toMatchObject({ text: 'a', bold: true })
    expect(reader.change(before, { text: '# b' })).toMatchObject({ rich: [{ kind: 'heading', level: 1 }] })
    expect(reader.change(before, { markdown: false })).toMatchObject({ rich: [] })
    expect(reader.change(before, { size: 20 })).toMatchObject({ rich: before.rich, look: { size: 20 } })
  })

  it('speaks its spans', () => {
    const block = blockOf({ type: 'text', spans: ['one ', { text: 'two', bold: true, url: 'javascript:alert(1)' }] })
    expect(block.text).toBe('one two')
    expect(block.rich[0].spans[1]).toMatchObject({ bold: true, url: null })
  })
})
