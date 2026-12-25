// 模组用到关着的权限或选项时，应用自己的询问。模组写的话单独放在一个框里，窗口的样子模组做不出来
import { fieldsOf, isFields, textOf, type Fields } from '../read'
import type { InstalledMod, ModPermissionId } from '../types'
import { isPermission } from '../manage/permissions'

/** 弹窗可能正好出现在用户要点的地方，头一小会儿不收“同意”和“不再提示” */
export const CONSENT_READY_MS = 500
/** 一直没人理就当作拒绝，脚本不会永远等下去 */
export const CONSENT_WAIT_MS = 60_000

export type ConsentAnswer = 'allow' | 'deny' | 'never'
export interface ConsentWish { permission: ModPermissionId | null, title: string, description: string }
export interface ConsentQuestion { mod: InstalledMod, wish: ConsentWish, reason: string, canMute: boolean }

function wishOf(mod: InstalledMod, input: Fields): ConsentWish | null {
  const permission = textOf(input.permission)
  if (permission) return isPermission(permission) ? { permission, title: '', description: '' } : null
  const key = isFields(input.setting) ? textOf(input.setting.key) : textOf(input.setting)
  const setting = mod.manifest.settings.find(one => one.key === key)
  return setting ? { permission: null, title: setting.title, description: setting.description } : null
}

/** 认不出要什么时是空，后端当作没有问过 */
export function readConsent(mod: InstalledMod | null, input: Fields): ConsentQuestion | null {
  const wish = mod && wishOf(mod, fieldsOf(input))
  return wish ? { mod, wish, reason: textOf(input.reason) ?? '', canMute: input.canMute === true } : null
}
