import { describe, expect, it } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import type { ModLoginSpec, ModPageTarget, ModSourceSpec } from '../../types'
import { ModDropTracker } from '../fileDrop'
import { droppedMod, homeTakeover, loginSources, LX_HOST, lxScripts, modGroups, qualityChoices, switchedOn } from '../overview'

const page: ModPageTarget = { page: 'start', params: {}, playlist: null, album: null, artist: null, section: null }
const idsOf = (mods: Array<{ manifest: { id: string } }>) => mods.map(mod => mod.manifest.id)

function lxScript(id: string) {
  const script = modOf({ id })
  return { ...script, manifest: { ...script.manifest, kind: 'lx' as const } }
}

function homeMod(id: string, homeTurn: number, whole = false) {
  return modOf({
    id, allowed: ['ui.home', 'ui.page'], over: { homeTurn },
    contributions: {
      home: { page: whole ? page : null, order: [], hidden: [] },
      pages: [{ id: 'start', title: 'Start', icon: null, description: '', inset: null, hidden: false }],
    },
  })
}

describe('the list of mods', () => {
  it('hides LX scripts behind their host, but never loses them', () => {
    const [script, host, own] = [lxScript('lx.a'), modOf({ id: LX_HOST, over: { bundled: true } }), modOf()]
    const grouped = modGroups([script, host, own])
    expect([idsOf(grouped.installed), idsOf(grouped.bundled)]).toEqual([['com.example.test'], [LX_HOST]])
    expect(idsOf(modGroups([script, own]).installed)).toEqual(['lx.a', 'com.example.test'])
    expect(idsOf(lxScripts([script, host, own]))).toEqual(['lx.a'])
  })

  it('shows a halted mod as off', () => {
    expect([switchedOn(modOf()), switchedOn(modOf({ over: { halt: 'faulty' } })), switchedOn(modOf({ over: { enabled: false } }))])
      .toEqual([true, false, false])
  })
})

describe('who owns the home page', () => {
  it('is the app when nobody asks or everybody was declined', () => {
    expect(homeTakeover([modOf()])).toMatchObject({ asking: [], owner: null, replaced: false, explanation: 'mods.home_free' })
    const declined = homeTakeover([homeMod('a', -1, true)])
    expect(declined).toMatchObject({ owner: null, replaced: false, pickable: true })
    expect(idsOf(declined.asking)).toEqual(['a'])
  })

  it('is the one the user picked, then the first that asked', () => {
    expect(homeTakeover([homeMod('a', 0), homeMod('b', 2), homeMod('c', 1)]).owner?.manifest.id).toBe('c')
    expect(homeTakeover([homeMod('a', 0), homeMod('b', 0)]).owner?.manifest.id).toBe('a')
  })

  it('tells a whole page from a new order', () => {
    expect(homeTakeover([homeMod('a', 0, true)])).toMatchObject({ replaced: true, pickable: false, explanation: 'mods.home_replaced' })
    expect(homeTakeover([homeMod('a', 0)])).toMatchObject({ replaced: false, explanation: 'mods.home_arranged' })
  })

  it('leaves out mods that may not, do not run, or name a missing page', () => {
    const whole = homeMod('a', 0, true)
    const missing = { ...whole, contributions: { ...whole.contributions, pages: [] } }
    expect(homeTakeover([{ ...whole, allowed: ['ui.page'] }, { ...whole, allowed: ['ui.home'] }, { ...whole, running: false }, missing]).asking).toEqual([])
  })
})

describe('the qualities of sources', () => {
  const sourceOf = (over: Partial<ModSourceSpec>): ModSourceSpec =>
    ({ name: 'Radio', qualities: [], methods: [], login: null, icon: null, levels: [], kinds: [], tags: [], linkHosts: [], ...over })
  const level = (id: string, title: string) => ({ id, title, detail: null, like: null })

  it('lists only sources with names of their own', () => {
    const plain = modOf({ contributions: { source: sourceOf({ qualities: ['high'] }) } })
    const named = modOf({
      id: 'b', contributions: { source: sourceOf({ qualities: ['high', 'high', 'studio', 'secret'], levels: [level('studio', 'Studio\n master')] }) },
      over: { quality: 'studio', downloadQuality: 'gone' },
    })
    const [choice, ...others] = qualityChoices([plain, named, modOf()], false)
    expect(others).toEqual([])
    expect(choice).toMatchObject({ modId: 'b', name: 'Radio', picked: 'studio' })
    expect(choice.levels).toEqual([
      { id: 'high', title: '', common: 'settings.q_exhigh', detail: '' },
      { id: 'studio', title: 'Studio master', common: '', detail: '' },
    ])
    expect(qualityChoices([named], true)[0].picked).toBe('')
  })

  it('lists accounts of sources that may sign in', () => {
    const login: ModLoginSpec = { hint: '', fields: [], form: true, qr: false, web: null }
    const contributions = { source: sourceOf({ login }) }
    expect(idsOf(loginSources([modOf({ id: 'a', allowed: ['account'], contributions }), modOf({ id: 'b', contributions }), modOf()]))).toEqual(['a'])
  })
})

describe('dropping files', () => {
  it('takes the first file that can be installed', () => {
    expect(droppedMod(['/a.png', '/b.ZIP', '/c.js'])).toBe('/b.ZIP')
    expect(droppedMod(['/a.json'])).toBeNull()
  })

  it('lights up only for mods and hands over one path', () => {
    let enabled = true
    const tracker = new ModDropTracker(() => enabled)
    tracker.handle({ type: 'enter', paths: ['/a.png'] })
    expect(tracker.active).toBe(false)
    tracker.handle({ type: 'enter', paths: ['/a.zip'] })
    tracker.handle({ type: 'over' })
    expect(tracker.active).toBe(true)
    expect(tracker.handle({ type: 'drop', paths: ['/a.zip'] })).toEqual({ path: '/a.zip', unsupported: false })
    expect(tracker.active).toBe(false)
    expect(tracker.handle({ type: 'drop', paths: ['/a.png'] })).toEqual({ path: null, unsupported: true })
    expect(tracker.handle({ type: 'drop', paths: [] }).unsupported).toBe(false)
    enabled = false
    expect(tracker.handle({ type: 'drop', paths: ['/a.zip'] }).path).toBeNull()
  })
})
