// 每个音源都能分别打开的同步，默认关着，由用户决定要不要告诉平台
import type { InstalledMod } from '../types'

/** 收藏和取消收藏歌曲、听过的歌 */
export type ModSync = 'likes' | 'plays'
const METHODS: Record<ModSync, string> = { likes: 'like', plays: 'played' }

/** 这个模组的音源现在做不做得了。关着、没给音源权限或者没写这个方法都算做不了 */
export const offers = (mod: InstalledMod, method: string): boolean =>
  mod.running && mod.allowed.includes('source') && !!mod.contributions.source?.methods.includes(method)

/** 设置里要不要给出这个开关。登录过期时留着，重新登录以后接着用 */
const offered = (mod: InstalledMod, sync: ModSync): boolean =>
  offers(mod, METHODS[sync]) && (!mod.contributions.source?.login || mod.accountName !== null)

export const offeredSyncs = (mod: InstalledMod): ModSync[] =>
  (Object.keys(METHODS) as ModSync[]).filter(sync => offered(mod, sync))

const signedIn = (mod: InstalledMod): boolean =>
  !mod.contributions.source?.login || (mod.accountName !== null && !mod.accountExpired)

/** 用户打开了，模组也做得了，账号还登录着 */
export const syncs = (mod: InstalledMod, sync: ModSync): boolean =>
  mod.synced.includes(sync) && offered(mod, sync) && signedIn(mod)
