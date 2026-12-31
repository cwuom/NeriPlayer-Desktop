import { readdirSync, readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import en from '../en.json'
import ja from '../ja.json'
import zhCN from '../zh-CN.json'
import zhTW from '../zh-TW.json'

const LANGUAGES = { 'zh-CN': zhCN, 'zh-TW': zhTW, en, ja }
const root = resolve(__dirname, '../..')
const files = readdirSync(root, { recursive: true, encoding: 'utf8' })
  .filter(file => /\.(?:vue|ts)$/.test(file) && !file.includes('__tests__'))

const hasText = (messages: unknown, key: string) =>
  typeof key.split('.').reduce<unknown>((node, name) => (node as Record<string, unknown> | undefined)?.[name], messages) === 'string'

/** 写死在 `t('…')` 里的名字；拼出来的在这里认不出 */
function* textKeys(source: string) {
  for (const [, key] of source.matchAll(/(?<![\w.])\$?t\(\s*'([\w-]+(?:\.[\w-]+)+)'\s*[,)]/g)) yield key
}

describe('names of texts in the interface', () => {
  const used = files.flatMap(file => [...textKeys(readFileSync(join(root, file), 'utf8'))].map(key => ({ file, key })))

  // 名字写错时界面上直接显示这个名字，例如按钮上写着 player.radio
  it('all exist in every language', () => {
    expect(used.length).toBeGreaterThan(1000)
    const missing = used.flatMap(({ file, key }) => Object.entries(LANGUAGES)
      .filter(([, messages]) => !hasText(messages, key))
      .map(([language]) => `${file}: ${key} (${language})`))
    expect([...new Set(missing)]).toEqual([])
  })
})

describe('characters', () => {
  // 日文也用“来、会、个”，不算进去
  it.each([
    ['zh-TW', JSON.stringify(zhTW), /[网过这们个对时说为来发会经现实开关]/g],
    ['ja', JSON.stringify(ja), /[网过这们对时说为发经现实开关]/g],
  ])('of simplified Chinese stay out of %s', (_, texts, simplified) => {
    expect(texts.match(simplified) ?? []).toEqual([])
  })
})
