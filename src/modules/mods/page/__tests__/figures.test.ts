import { describe, expect, it } from 'vitest'
import {
  areaPath, barFraction, chartInk, chartNumber, chartPoints, chartRange, chartWords, donutArcs, labelStep, linePath, shownLabels, statColumns,
} from '../chart'
import { pageSlots } from '../slots'
import { cardBlocks, everyBlock, findBlock, keysBeside, replaceBlock } from '../tree'
import { blockOf, readerOf } from './readers'

describe('charts', () => {
  const line = (values: number[], more = {}) => blockOf({ type: 'chart', series: [{ title: 'a', values }], ...more })

  it('leaves room when all values are the same', () => {
    expect(chartRange(line([4, 8]))).toEqual({ low: 0, high: 8 })
    expect(chartRange(line([-4, -4]))).toEqual({ low: -4, high: -3 })
    expect(chartRange(line([]))).toEqual({ low: 0, high: 1 })
    expect(chartRange(line([4], { min: 2, max: 3 }))).toEqual({ low: 2, high: 3 })
  })

  it('draws a line that never overshoots', () => {
    const points = chartPoints([0, 10, 5], { low: 0, high: 10 }, 100, 50)
    expect(points).toEqual([{ x: 0, y: 50 }, { x: 50, y: 0 }, { x: 100, y: 25 }])
    expect(linePath(points)).toBe('M0 50C25 50 25 0 50 0C75 0 75 25 100 25')
    expect(areaPath(points, 50)).toBe('M0 50C25 50 25 0 50 0C75 0 75 25 100 25L100 50L0 50Z')
    expect(chartPoints([3], { low: 0, high: 10 }, 100, 50)[0].x).toBe(50)
    expect([linePath([]), areaPath([], 9)]).toEqual(['', ''])
  })

  it('writes every second label when they do not fit', () => {
    expect(labelStep(7, 20, 300)).toBe(1)
    expect(labelStep(7, 100, 300)).toBe(2)
    expect(labelStep(1, 100, 1)).toBe(1)
    expect(shownLabels(['a', 'b', 'c', 'd'], 2).map(label => label.text)).toEqual(['b', 'd'])
  })

  it('splits a donut', () => {
    const donut = blockOf({ type: 'chart', kind: 'donut', unit: '%', items: [{ title: 'a', value: 3 }, { title: 'b', value: 1, label: 'one' }] })
    const arcs = donutArcs(donut)
    expect(arcs[0].from + arcs[0].length).toBeLessThan(0.75)
    expect(arcs[1].from).toBeGreaterThan(0.75)
    expect(donutArcs({ ...donut, slices: donut.slices.slice(0, 1) })).toEqual([{ from: 0, length: 1 }])
    expect(donutArcs({ ...donut, slices: [{ ...donut.slices[0], value: 0 }] })).toEqual([{ from: 0, length: 0 }])
    expect(chartWords(donut)).toBe('a 3%, b one')
  })

  it('writes numbers and picks inks', () => {
    expect([chartNumber(3), chartNumber(3.14159)]).toEqual(['3', '3.1'])
    expect(chartWords(line([4, 8], { unit: 'h' }))).toBe('a 4–8h')
    expect([chartInk(null, 0), chartInk(null, 1)]).toEqual(['var(--md-primary)', 'var(--md-tertiary)'])
    expect(chartInk(null, 5)).toContain('60%')
  })

  it('measures bars and columns', () => {
    const bars = blockOf({ type: 'bars', items: [{ title: 'a', value: 5 }, { title: 'b', value: 10 }] })
    expect(bars.items.map(bar => barFraction(bars, bar))).toEqual([0.5, 1])
    expect(barFraction({ ...bars, max: 4 }, bars.items[0])).toBe(1)
    expect(barFraction({ ...bars, items: [] }, { title: '', value: 0, label: '' })).toBe(0)
    expect([statColumns(700, 9), statColumns(400, 3), statColumns(400, 9), statColumns(400, 0)]).toEqual([4, 3, 2, 1])
  })
})

describe('the space between blocks', () => {
  it('joins controls into one card', () => {
    const blocks = readerOf().reader.blocks([
      { type: 'heading' }, { type: 'switch' }, { type: 'list', items: ['a'] }, { type: 'list' }, { type: 'search' }, { type: 'space' }, { type: 'text' },
      { type: 'divider' }, { type: 'heading' },
    ])
    expect(pageSlots(blocks).map(slot => slot.gap)).toEqual([0, 8, 0, 12, 12, 0, 0, 16, 24])
    expect(pageSlots(blocks).map(slot => [slot.joinsPrevious, slot.joinsNext]).slice(0, 4)).toEqual([[false, false], [false, true], [true, false], [false, false]])
  })
})

describe('the tree', () => {
  const blocks = readerOf().reader.blocks([
    { type: 'view', id: 'box', items: [{ type: 'pager', id: 'p', pages: [{ blocks: [{ type: 'text', id: 'deep', text: 'a' }] }] }] },
    { type: 'text', id: 'top' },
  ])

  it('finds and replaces at any depth', () => {
    expect(findBlock(blocks, 'deep')?.type).toBe('text')
    expect(findBlock(blocks, 'none')).toBeNull()
    expect(everyBlock(blocks).map(block => block.key)).toEqual(['box', 'p', 'deep', 'top'])
    const next = replaceBlock(blocks, 'deep', block => ({ ...block }))
    expect(next[0]).not.toBe(blocks[0])
    expect(next[1]).toBe(blocks[1])
    expect(replaceBlock(blocks, 'none', block => ({ ...block }))).toBe(blocks)
  })

  it('knows which keys are taken elsewhere', () => {
    expect([...keysBeside(blocks, blocks[0])]).toEqual(['box', 'top'])
    expect(keysBeside(blocks, blocks[1]).size).toBe(0)
  })

  it('shows only the start of a page in a card', () => {
    const items = Array.from({ length: 30 }, (_, index) => ({ id: index + 1, title: `t${index}` }))
    const made = cardBlocks(readerOf().reader.blocks([
      { type: 'list', items, more: { '@': 1 } }, { type: 'songs', items }, { type: 'songs', items, rows: 3 }, { type: 'view', items: [{ type: 'covers', grid: true, items }] },
      { type: 'text' },
    ]))
    expect(made).toHaveLength(4)
    expect(made.slice(0, 3).map(block => 'items' in block && block.items.length)).toEqual([5, 5, 20])
    expect(made[3]).toMatchObject({ inside: [{ items: { length: 6 } }] })
    expect(made[0]).toMatchObject({ paging: null })
  })
})
