import { describe, expect, it } from 'vitest'
import en from '@/i18n/en.json'
import ja from '@/i18n/ja.json'
import zhCN from '@/i18n/zh-CN.json'
import zhTW from '@/i18n/zh-TW.json'
import { HOME_SECTION_GROUPS } from '../homeLayout'
import { homeSectionTitleKey } from '../homeSectionTitles'

const lookup = (messages: unknown, key: string) =>
  key.split('.').reduce<unknown>((value, part) => (value as Record<string, unknown> | undefined)?.[part], messages)

describe('home section names', () => {
  it('names every section in every language', () => {
    for (const messages of [zhCN, zhTW, en, ja]) {
      for (const id of Object.values(HOME_SECTION_GROUPS).flat()) {
        expect(lookup(messages, homeSectionTitleKey(id)), id).toEqual(expect.any(String))
      }
    }
  })
})
