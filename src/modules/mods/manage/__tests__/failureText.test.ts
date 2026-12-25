import { describe, expect, it } from 'vitest'
import { failureText, tellText } from '../failureText'

describe('failures in plain words', () => {
  it.each([
    [{ problem: 'missingName', detail: '' }, { key: 'mods.problem_name', args: [''] }],
    [{ problem: 'invalidHost', detail: 'a b' }, { key: 'mods.problem_host', args: ['a b'] }],
    [{ problem: 'packageTooLarge', detail: '' }, { key: 'mods.problem_pack_size', args: [512, 32] }],
    [{ problem: 'somethingNew', detail: '' }, { key: 'mods.load_failed', args: ['somethingNew'] }],
    [{ problem: 'somethingNew', detail: 'why' }, { key: 'mods.load_failed', args: ['why'] }],
  ])('explains a manifest problem', (error, expected) => {
    expect(failureText(error)).toEqual(expected)
  })

  it.each([
    [{ message: 'x', code: 'timeout' }, { key: 'mods.failure_timeout' }],
    [{ message: 'x', code: 'insecure' }, { key: 'mods.url_must_be_https' }],
    [{ message: 'x', code: 'denied:ui.page' }, { key: 'mods.missing_permission', args: [{ key: 'mods.permission_page' }] }],
    [{ message: 'x', code: 'signed-out:netease' }, { key: 'mods.failure_signed_out', args: [{ key: 'settings.netease_account' }] }],
    [{ message: 'mod is not running', code: null }, { key: 'mods.failure_stopped' }],
    [{ message: 'the sign-in has expired, please sign in again', code: 'account-expired' }, { key: 'mods.failure_expired' }],
  ])('knows the reasons of the app', (error, expected) => {
    expect(failureText(error)).toEqual(expected)
  })

  it.each([
    { message: 'my own words', code: null }, { message: 'my own words', code: 'account-expired' },
    { message: 'my own words', code: 'denied:root' }, { message: 'my own words', code: 'signed-out:other' }, new Error('my own words'),
  ])('repeats what the mod said otherwise', (error) => {
    expect(failureText(error, 'mods.login_failed')).toEqual({ key: 'mods.login_failed', args: ['my own words'] })
  })

  it('translates the parts first', () => {
    const t = (key: string, args: unknown[]) => `${key}(${args.join()})`
    expect(tellText(t, { key: 'a', args: [{ key: 'b' }, 1, 'c'] })).toBe('a(b(),1,c)')
    expect(tellText(t, { key: 'a' })).toBe('a()')
  })
})
