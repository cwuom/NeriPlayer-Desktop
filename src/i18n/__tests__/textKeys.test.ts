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
