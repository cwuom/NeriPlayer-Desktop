import { describe, expect, it } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import type { ModCard, ModHomeSpec, ModPageSpec, ModPageTab, ModPermissionId, ModSourceSpec } from '../../types'
import { pageTarget } from '../../page/reader'
import { buttonInput, listedPages, pageSpecOf, placedButtons, placedCards, placedTabs, splitButtons, subjectOf, targetAbout } from '../bars'
import { arrangeHome, hidesAll, homeOwner, isRestarting } from '../homes'

const ALL: ModPermissionId[] = ['ui.bar', 'ui.page', 'ui.home', 'source']
const spec = (id: string): ModPageSpec => ({ id, title: `Page ${id}`, icon: null, description: '', inset: null, hidden: false })
const tab = (id: string, page: string, over: Partial<ModPageTab> = {}): ModPageTab =>
  ({ id, place: 'library', page: pageTarget(page), title: null, icon: null, source: false, ...over })
const button = (id: string, page: string | null = null) =>
  ({ id, place: 'home.top', title: 'x'.repeat(60), icon: null, badge: null, page: page ? pageTarget(page) : null })
const card = (id: string, page: string): ModCard => ({ id, place: 'playlist', page: pageTarget(page), title: null })
const source = { name: 's' } as unknown as ModSourceSpec

describe('buttons', () => {
  const contributions = { buttons: ['a', 'b', 'c', 'd', 'e'].map(id => button(id)), pages: [spec('p')] }

  it('need the permission and are few', () => {
    const placed = placedButtons([modOf({ allowed: ALL, contributions })], 'home.top')
    expect(placed.map(one => one.id)).toEqual(['a', 'b', 'c', 'd'])
    expect(placed[0].title).toHaveLength(40)
    expect(placedButtons([modOf({ allowed: ['ui.page'], contributions })], 'home.top')).toEqual([])
    expect(placedButtons([modOf({ allowed: ALL, contributions })], 'library.top')).toEqual([])
  })

  it('that open a page need pages', () => {
    const mod = modOf({ allowed: ['ui.bar'], contributions: { buttons: [button('a', 'p'), button('b')] } })
    expect(placedButtons([mod], 'home.top').map(one => one.id)).toEqual(['b'])
  })

  it('go into a menu when there are many', () => {
    expect(splitButtons([1, 2], 2)).toEqual({ visible: [1, 2], rest: [] })
    expect(splitButtons([1, 2, 3], 2)).toEqual({ visible: [1], rest: [2, 3] })
  })
})

describe('tabs and cards', () => {
  it('only point at pages that exist', () => {
    const contributions = { source, pages: [spec('p')], tabs: [tab('a', 'none'), tab('b', 'p', { source: true }), tab('c', 'p', { title: 'Mine', source: true })] }
    expect(placedTabs([modOf({ allowed: ALL, contributions })], 'library').map(({ id, title, source: own }) => [id, title, own]))
      .toEqual([['b', 'Page p', true], ['c', 'Mine', false]])
    expect(placedTabs([modOf({ allowed: ['ui.bar', 'ui.page'], contributions })], 'library').some(one => one.source)).toBe(false)
    expect(placedTabs([modOf({ allowed: ['ui.bar'], contributions })], 'library')).toEqual([])
  })

  it('can show a page that stays out of the details', () => {
    const contributions = { pages: [{ ...spec('p'), hidden: true }], tabs: [tab('a', 'p')], cards: [card('b', 'p')] }
    const mod = modOf({ allowed: ALL, contributions })
    expect(placedTabs([mod], 'library').map(one => one.id)).toEqual(['a'])
    expect(placedCards([mod], 'playlist').map(one => one.id)).toEqual(['b'])
    expect(pageSpecOf(mod, 'p')?.title).toBe('Page p')
    expect(listedPages(mod)).toEqual([])
  })

  it('are listed in the details while the mod may have pages', () => {
    const contributions = { pages: [spec('a'), { ...spec('b'), hidden: true }, spec('c')] }
    expect(listedPages(modOf({ allowed: ALL, contributions })).map(one => one.id)).toEqual(['a', 'c'])
    expect(listedPages(modOf({ allowed: ['ui.bar'], contributions }))).toEqual([])
    expect(listedPages(modOf({ allowed: ALL, contributions, over: { running: false } }))).toEqual([])
  })

  it('are at most two cards of a mod', () => {
    const contributions = { pages: [spec('p')], cards: [card('a', 'p'), card('x', 'none'), card('b', 'p'), card('c', 'p')] }
    const mods = [modOf({ allowed: ALL, contributions })]
    expect(placedCards(mods, 'playlist.top').map(one => one.id)).toEqual(['a', 'b'])
    expect(placedCards(mods, 'home')).toEqual([])
  })
})

describe('what a page is about', () => {
  it('goes into the params without replacing the own ones', () => {
    const subject = subjectOf('playlist.top', { id: 1 })
    expect(targetAbout({ ...pageTarget('p'), params: { a: 1 } }, subject).params).toEqual({ playlist: { id: 1 }, a: 1 })
    expect(targetAbout({ ...pageTarget('p'), params: { playlist: 'own' } }, subject).params).toEqual({ playlist: 'own' })
    expect(targetAbout(pageTarget('p'), null).params).toEqual({})
    expect(buttonInput(subject)).toEqual({ target: 'playlist', playlist: { id: 1 } })
    expect(buttonInput(subjectOf('home.top', undefined))).toBeNull()
    expect(subjectOf('player.top', { id: 2 })?.kind).toBe('song')
  })
})

describe('Home', () => {
  const home: ModHomeSpec = { page: pageTarget('p'), order: [], hidden: [] }
  const owner = (id: string, homeTurn: number, over = {}) =>
    modOf({ id, allowed: ALL, contributions: { home, pages: [spec('p')], ...over }, over: { homeTurn } })

  it('belongs to the first in line', () => {
    expect(homeOwner([owner('com.a', 0), owner('com.b', 9), owner('com.c', 4), owner('com.d', -1)])?.manifest.id).toBe('com.c')
    expect(homeOwner([owner('com.d', -1)])).toBeNull()
    expect(homeOwner([owner('com.a', 1, { pages: [] })])).toBeNull()
  })

  it('waits for a mod that restarts', () => {
    const quiet = modOf({ id: 'com.a', allowed: ALL })
    expect(isRestarting([quiet], 'com.a')).toBe(true)
    expect(isRestarting([owner('com.a', 1)], 'com.a')).toBe(false)
    expect(isRestarting([modOf({ id: 'com.a' })], 'com.a')).toBe(false)
  })

  it('is arranged without bringing back what the user hid', () => {
    expect(arrangeHome(['a', 'b', 'c'], { order: ['c', 'x', 'c'], hidden: ['a'] })).toEqual(['c', 'b'])
    expect(arrangeHome(['a', 'b'], { order: ['b'], hidden: ['a', 'b'] })).toEqual(['b', 'a'])
    expect([hidesAll(['a'], ['a', 'b']), hidesAll([], ['a']), hidesAll(['a', 'c'], ['a'])]).toEqual([true, false, false])
  })
})
