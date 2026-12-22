import { describe, expect, it } from 'vitest'
import en from '@/i18n/en.json'
import ja from '@/i18n/ja.json'
import zhCN from '@/i18n/zh-CN.json'
import zhTW from '@/i18n/zh-TW.json'
import {
  ROAMING_GROUPS, ROAMING_MODES, roamingModeById, roamingModesOf,
} from '../roamingModes'

describe('roaming modes', () => {
  it('sends strategies as the mode itself and scenes as a sub mode', () => {
    expect(roamingModeById('EXPLORE')).toEqual({ id: 'EXPLORE', group: 'mode', mode: 'EXPLORE', subMode: null })
    expect(roamingModeById('NIGHT_EMO')).toEqual({ id: 'NIGHT_EMO', group: 'mood', mode: 'SCENE_RCMD', subMode: 'NIGHT_EMO' })
    expect(roamingModeById('nope')).toBeNull()
    // 调台没开时指针停在第一个台，也就是按「开始漫游」会播的那个
    expect(roamingModesOf(ROAMING_GROUPS[0])[0].id).toBe('DEFAULT')
  })

  it('keeps every id unique and in one group', () => {
    expect(new Set(ROAMING_MODES.map(mode => mode.id)).size).toBe(ROAMING_MODES.length)
    expect(ROAMING_GROUPS.map(group => roamingModesOf(group).length))
      .toEqual([3, 9, 7, 20, 6])
  })

  it('has a name for every mode in every language', () => {
    for (const messages of [zhCN, zhTW, en, ja]) {
      expect(Object.keys(messages.roaming.modes).sort()).toEqual(ROAMING_MODES.map(mode => mode.id).sort())
    }
  })
})
