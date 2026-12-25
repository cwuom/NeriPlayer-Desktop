import { describe, expect, it, vi } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import type { ModLoginSpec, ModQrState } from '../../types'
import {
  accountText, canRenewCode, confirmsByHand, LOGIN_IDLE, loginForm, loginWays, ModLogin, QR_POLLS, shownBadge, type ModLoginPort, type ModLoginState,
} from '../login'
import { modServerHost } from '../server'

const field = (key: string, type = 'text') => ({ key, title: key, type, placeholder: '' })
const specOf = (over: Partial<ModLoginSpec> = {}): ModLoginSpec => ({ hint: '', fields: [], form: false, qr: false, web: null, ...over })
const CODE = { text: 'code', hint: 'scan', ticket: { id: 1 } }

function sessionOf(port: Partial<ModLoginPort>) {
  const states: ModLoginState[] = []
  const session = new ModLogin({
    login: () => Promise.resolve(''), startQr: () => Promise.resolve(CODE), checkQr: () => Promise.resolve('waiting'),
    openWeb: () => Promise.resolve(null), ...port,
  }, state => states.push(state), () => Promise.resolve())
  return { session, states, last: () => states[states.length - 1] }
}

describe('the login form', () => {
  it('offers the declared ways and asks the user when the page cannot tell', () => {
    expect(loginWays(specOf({ form: true, qr: true, web: { url: 'https://a.example', done: [] } }))).toEqual(['web', 'form', 'qr'])
    expect(confirmsByHand(specOf({ web: { url: 'https://a.example', done: ['sid'] } }))).toBe(false)
    expect(confirmsByHand(specOf({ web: { url: 'https://a.example', done: [] } }))).toBe(true)
  })

  it('hands over every field and the servers the user typed', () => {
    const spec = specOf({ form: true, fields: [field('name'), field('server', 'server')] })
    expect(loginForm(spec, { server: ' nas.example:8080 ' })).toEqual({
      values: { name: '', server: 'https://nas.example:8080' }, hosts: ['nas.example:8080'],
    })
    expect(loginForm(spec, { server: 'not a host' })).toBeNull()
  })

  it.each([
    ['nas.example', 'nas.example:443'], ['http://nas.example/x', 'nas.example:80'], ['http://192.168.1.2:4533', '192.168.1.2:4533'],
    ['ftp://nas.example', null], ['', null], ['https://', null], ['http://[::1]:80', null],
  ])('allows only the host and port of %s', (address, host) => {
    expect(modServerHost(address)).toBe(host)
  })
})

describe('a login in progress', () => {
  it('submits the form and finishes', async () => {
    const login = vi.fn(() => Promise.resolve('me'))
    const { session, states, last } = sessionOf({ login })
    await session.submit(specOf({ fields: [field('name')] }), { name: 'a' })
    expect(login).toHaveBeenCalledWith({ values: { name: 'a' }, hosts: [] })
    expect(states[0].busy).toBe(true)
    expect(last()).toEqual({ ...LOGIN_IDLE, done: true })
  })

  it('does not submit a wrong server address', async () => {
    const login = vi.fn(() => Promise.resolve(''))
    const { session, last } = sessionOf({ login })
    await session.submit(specOf({ fields: [field('server', 'server')] }), { server: '' })
    expect(login).not.toHaveBeenCalled()
    expect(last().error).toEqual({ key: 'mods.login_bad_server' })
  })

  it('shows why it failed', async () => {
    const { session, last } = sessionOf({ login: () => Promise.reject(new Error('no such user')) })
    await session.submit(specOf(), {})
    expect(last()).toEqual({ ...LOGIN_IDLE, error: { key: 'mods.login_failed', args: ['no such user'] } })
  })

  it('goes back when the user closes the page', async () => {
    const { session, last } = sessionOf({})
    await session.openWeb()
    expect(last()).toEqual(LOGIN_IDLE)
    const signedIn = sessionOf({ openWeb: () => Promise.resolve('me') })
    await signedIn.session.openWeb()
    expect(signedIn.last().done).toBe(true)
  })

  it('follows a code until it is scanned and confirmed', async () => {
    const answers: ModQrState[] = ['waiting', 'scanned', 'done']
    const { session, states, last } = sessionOf({ checkQr: () => Promise.resolve(answers.shift() ?? 'expired') })
    await session.showCode()
    expect(states.map(state => state.code?.state)).toEqual([undefined, 'waiting', 'waiting', 'scanned', undefined])
    expect(last().done).toBe(true)
  })

  it('offers a new code when this one runs out, or when nobody scans it', async () => {
    const expired = sessionOf({ checkQr: () => Promise.resolve('expired') })
    await expired.session.showCode()
    expect(canRenewCode(expired.last())).toBe(true)

    const checkQr = vi.fn(() => Promise.resolve<ModQrState>('waiting'))
    const ignored = sessionOf({ checkQr })
    await ignored.session.showCode()
    expect(checkQr).toHaveBeenCalledTimes(QR_POLLS)
    expect(ignored.last().code?.state).toBe('expired')
  })

  it('forgives a lost connection twice in a row', async () => {
    const steps: Array<ModQrState | Error> = [new Error('1'), new Error('2'), 'waiting', new Error('3'), 'done']
    const next = () => {
      const step = steps.shift()
      return step instanceof Error ? Promise.reject(step) : Promise.resolve(step ?? 'expired')
    }
    const { session, last } = sessionOf({ checkQr: next })
    await session.showCode()
    expect(last().done).toBe(true)

    const broken = sessionOf({ checkQr: () => Promise.reject(new Error('offline')) })
    await broken.session.showCode()
    expect(broken.last().error?.args).toEqual(['offline'])
    expect(canRenewCode(broken.last())).toBe(true)
  })

  it('forgets a code once the user moved on', async () => {
    const { session, states, last } = sessionOf({
      checkQr: () => { session.reset(); return Promise.resolve('done') },
    })
    await session.showCode()
    expect(last()).toEqual(LOGIN_IDLE)
    expect(states.some(state => state.done)).toBe(false)

    const early = sessionOf({ startQr: () => { early.session.reset(); return Promise.resolve(CODE) } })
    await early.session.showCode()
    expect(early.last()).toEqual(LOGIN_IDLE)
  })
})

describe('the account row', () => {
  it('says who is signed in', () => {
    const asked = (over: object) => accountText(modOf({ allowed: ['account'], over }))
    expect(accountText(modOf())).toEqual({ key: 'mods.account_not_allowed' })
    expect(asked({})).toEqual({ key: 'mods.account_provided_by', args: ['Test'] })
    expect(asked({ accountName: 'A' })).toEqual({ key: 'mods.account_signed_in', args: ['A'] })
    expect(asked({ accountName: 'A', accountExpired: true })).toEqual({ key: 'mods.account_expired', args: ['A'] })
  })

  it('hides a badge that ran out', () => {
    const card = { avatarUrl: null, detail: null, badge: 'Plus', expiresAt: 100 as number | null }
    expect([shownBadge(card, 99), shownBadge(card, 100), shownBadge({ ...card, expiresAt: null }, 100)]).toEqual(['Plus', null, 'Plus'])
  })
})
