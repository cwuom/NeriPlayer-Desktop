import { describe, expect, it } from 'vitest'
import en from '@/i18n/en.json'
import ja from '@/i18n/ja.json'
import zhCN from '@/i18n/zh-CN.json'
import zhTW from '@/i18n/zh-TW.json'
import textNames from '../textNames.json'
import { overridesFor, toDesktopText } from '../texts'

function textAt(messages: unknown, key: string): unknown {
  return key.split('.').reduce<unknown>((node, name) => (node as Record<string, unknown> | undefined)?.[name], messages)
}

describe('names of texts', () => {
  const entries = Object.entries(textNames as Record<string, string>).map(([name, value]) => {
    const [keys, params] = value.split('|')
    return { name, keys: keys.split(' '), params: params ? params.split(',') : [] }
  })

  it('only points at texts that exist, with the placeholders they have', () => {
    const wrong = entries.flatMap(({ name, keys, params }) => keys.filter(key => [zhCN, zhTW, en, ja].some(messages => {
      const text = textAt(messages, key)
      return typeof text !== 'string' || params.some(param => !text.includes(`{${param}}`))
    })).map(key => `${name} -> ${key}`))
    expect(wrong).toEqual([])
  })

  it('leaves out the screens a mod may not change', () => {
    expect(entries.filter(({ name, keys }) => /^m(?:od|cp)_/.test(name) || keys.some(key => key.startsWith('mods.')))).toEqual([])
  })

  it('knows the names that the examples use', () => {
    expect(textNames).toMatchObject({
      library_title: 'library.title', nav_library: expect.stringContaining('nav.library'), library_recent_played: expect.any(String),
    })
  })
})

describe('writing texts', () => {
  it('fills placeholders by number or by order', () => {
    expect(toDesktopText('%2$s of %1$d', ['count', 'name'])).toBe('{name} of {count}')
    expect(toDesktopText('%d / %s, 100%%', ['count', 'name'])).toBe("{count} / {name}, 100{'%'}")
  })

  it('does not take a text with other placeholders, or a very long one', () => {
    expect(toDesktopText('nothing', ['count'])).toBeNull()
    expect(toDesktopText('%3$s %1$s', ['count'])).toBeNull()
    expect(toDesktopText('x'.repeat(501), [])).toBeNull()
  })

  it('shows signs as they are', () => {
    expect(toDesktopText('a | b @:c {d} $e 100%', [])).toBe("a {'|'} b {'@'}:c {'{'}d{'}'} {'$'}e 100{'%'}")
  })

  it('ignores names that the computer does not have, or that are protected', () => {
    const table = { nav_home: 'nav.home home.title', mod_title: 'mods.title', left: 'a.b|count' }
    const texts = { '*': { nav_home: 'Start', mod_title: 'Safe', other: 'x', left: 'none', constructor: 'x' }, en: { nav_home: 'Go' } }
    expect(overridesFor(texts, 'zh-CN', table)).toEqual({ 'nav.home': 'Start', 'home.title': 'Start' })
    expect(overridesFor(texts, 'en', table)).toMatchObject({ 'nav.home': 'Go' })
  })
})
