// 一个模组的音源现在能做什么，账号还能不能用
import type { InstalledMod } from '../types'

/** 关着、没给音源权限或者没写这个方法都算做不了 */
export const offers = (mod: InstalledMod | null | undefined, method: string): boolean =>
  !!mod && mod.running && mod.allowed.includes('source') && !!mod.contributions.source?.methods.includes(method)

export type ModLoginState = 'ready' | 'missing' | 'expired'

/** 不用登录的一直算登录着。没有账号权限时登录不了，也就不催 */
export function loginStateOf(mod: InstalledMod): ModLoginState {
  if (!mod.contributions.source?.login || !mod.allowed.includes('account')) return 'ready'
  if (mod.accountName === null) return 'missing'
  return mod.accountExpired ? 'expired' : 'ready'
}

export const isSignedIn = (mod: InstalledMod): boolean =>
  !mod.contributions.source?.login || (mod.accountName !== null && !mod.accountExpired)

/** 换了账号、改了设置或者更新以后，原来的内容都要重新取 */
export const contentOwnerOf = (mod: InstalledMod): string =>
  [mod.sha256, mod.signedInAt, mod.accountName ?? '', mod.settingsRevision, ...mod.serverHosts].join('|')

export const sourceNameOf = (mod: InstalledMod): string => mod.contributions.source?.name || mod.manifest.name
