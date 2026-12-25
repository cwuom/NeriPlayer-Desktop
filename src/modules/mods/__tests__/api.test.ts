import { beforeEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

const api = await import('../api')

describe('mod commands', () => {
  beforeEach(() => { invoke.mockReset().mockResolvedValue(null) })

  it('turns the content into text on the way out and back again', async () => {
    invoke.mockResolvedValue('{"b":1,"a":[2]}')
    await expect(api.callMod('a.b', 'source.search', { query: '歌' }, { timeoutMs: 5, waiting: true })).resolves.toEqual({ b: 1, a: [2] })
    expect(invoke).toHaveBeenCalledWith('mod_call', { modId: 'a.b', method: 'source.search', input: '{"query":"歌"}', timeoutMs: 5, waiting: true })
    await api.callMod('a.b', 'x')
    expect(invoke).toHaveBeenLastCalledWith('mod_call', { modId: 'a.b', method: 'x', input: 'null', timeoutMs: api.DEFAULT_CALL_MS, waiting: false })
    await api.tapMod('a.b', 'menu.one', undefined)
    expect(invoke).toHaveBeenLastCalledWith('mod_tapped', { modId: 'a.b', method: 'menu.one', input: 'null' })
  })

  it('answers a request with a value or with a reason', async () => {
    await api.answerMod(1, { a: 1 })
    expect(invoke).toHaveBeenLastCalledWith('mod_answer', { id: 1, value: '{"a":1}' })
    await api.refuseMod(2, { message: 'no', code: null })
    expect(invoke).toHaveBeenLastCalledWith('mod_answer', { id: 2, refusal: { message: 'no', code: null } })
  })

  it('passes the failure on with its code', async () => {
    invoke.mockRejectedValue({ message: 'not allowed', code: 'denied:network' })
    await expect(api.listMods()).rejects.toMatchObject({ message: 'not allowed', code: 'denied:network' })
  })

  it('tells a wrong header from another failure', () => {
    expect(api.modRejectionOf({ problem: 'invalidId', detail: 'x' })).toEqual({ problem: 'invalidId', detail: 'x' })
    expect(api.modRejectionOf({ problem: 'missingName' })).toEqual({ problem: 'missingName', detail: '' })
    expect(api.modRejectionOf({ message: 'HTTP 404' })).toBeNull()
    expect(api.modRejectionOf(null)).toBeNull()
  })
})
