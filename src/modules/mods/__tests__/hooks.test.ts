import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { InstalledMod } from '../types'
import { modOf } from './fixtures'

const api = vi.hoisted(() => ({
  callMod: vi.fn(), emitToMods: vi.fn(() => Promise.resolve()), reportToMod: vi.fn(() => Promise.resolve()),
}))
vi.mock('../api', () => api)

import { emitHook, firstHookAnswer, foldHook, hasHook, hookListeners, setHookSubscribers } from '../hooks'

const HOOK = 'lyrics.load'
const listener = (id: string, over: Partial<InstalledMod> = {}) =>
  modOf({ id, allowed: ['lyrics.modify'], contributions: { hooks: [HOOK] }, over })

let mods: InstalledMod[] = []
setHookSubscribers(() => mods)
beforeEach(() => {
  mods = [listener('com.example.one'), listener('com.example.two')]
  vi.clearAllMocks()
})

const append = (_mod: InstalledMod, current: string, answer: unknown) => current + String(answer)

describe('mod hooks', () => {
  it('counts only running mods with the permission', () => {
    expect(hookListeners(HOOK)).toHaveLength(2)
    mods = [listener('com.example.one', { allowed: [] }), listener('com.example.two', { running: false }), modOf({ allowed: ['lyrics.modify'] })]
    expect(hasHook(HOOK)).toBe(false)
    expect(hasHook('unknown.hook')).toBe(false)
  })

  it('does nothing without a listener', async () => {
    mods = []
    const payload = vi.fn()
    emitHook('player.track', payload)
    expect(await foldHook(HOOK, 'a', append)).toBe('a')
    expect(await firstHookAnswer(HOOK, 'a', () => 'b')).toBeNull()
    expect(payload).not.toHaveBeenCalled()
    expect(api.callMod).not.toHaveBeenCalled()
  })

  it('hands every mod what the one before made of it', async () => {
    api.callMod.mockResolvedValueOnce('b').mockResolvedValueOnce('c')
    expect(await foldHook(HOOK, 'a', append, text => ({ text }))).toBe('abc')
    expect(api.callMod.mock.calls.map(call => call.slice(0, 3))).toEqual([
      ['com.example.one', HOOK, { text: 'a' }], ['com.example.two', HOOK, { text: 'ab' }],
    ])
    expect(api.callMod.mock.calls[0][3]).toEqual({ timeoutMs: 15_000 })
  })

  it('skips only the mod that failed and tells it why', async () => {
    api.callMod.mockRejectedValueOnce({ message: 'broken', code: null, at: { file: 'main.js', line: 3 } }).mockResolvedValueOnce('c')
    expect(await foldHook(HOOK, 'a', append)).toBe('ac')
    expect(api.reportToMod).toHaveBeenCalledWith('com.example.one', 'w', 'lyrics.load failed: broken (main.js:3)')
  })

  it('goes back to the start when a mod that changed something lost the permission', async () => {
    api.callMod.mockResolvedValueOnce('b').mockImplementationOnce(() => {
      mods = [listener('com.example.one', { allowed: [] }), mods[1]]
      return Promise.resolve('c')
    })
    expect(await foldHook(HOOK, 'a', append)).toBe('a')
  })

  it('takes the first usable answer', async () => {
    api.callMod.mockResolvedValueOnce('bad').mockResolvedValueOnce('good')
    const read = (_mod: InstalledMod, answer: unknown) => {
      if (answer === 'bad') throw new Error('unknown quality')
      return String(answer)
    }
    expect(await firstHookAnswer(HOOK, null, read)).toBe('good')
    expect(api.reportToMod).toHaveBeenCalledTimes(1)
  })

  it('ignores an answer that came after the mod was turned off', async () => {
    api.callMod.mockImplementationOnce(() => {
      mods = []
      return Promise.resolve('late')
    })
    expect(await firstHookAnswer(HOOK, null, (_mod, answer) => String(answer))).toBeNull()
  })

  it('prepares the content once for all listeners of an event', () => {
    mods = [modOf({ allowed: ['player.read'], contributions: { events: ['player.track'] } })]
    emitHook('player.track', () => ({ playing: true }))
    expect(api.emitToMods).toHaveBeenCalledWith('player.track', { playing: true })
  })
})
