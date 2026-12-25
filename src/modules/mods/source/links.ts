// 用户贴进搜索框的网址归哪个模组认。模组只看得到自己在 linkHosts 里写了的网站的链接
import { ruleCovers } from '../network'
import type { InstalledMod } from '../types'
import { offers } from './offers'

const MAX_URL_CHARS = 2_048
const MAX_HOSTS = 20
/** 内置平台的网站，它们的链接由应用自己认，谁都不能认领 */
const BUILT_IN = ['music.163.com', '163cn.tv', 'bilibili.com', 'b23.tv', 'youtube.com', 'youtu.be', 'youtube-nocookie.com']

const isBuiltIn = (host: string): boolean => BUILT_IN.some(site => host === site || host.endsWith(`.${site}`))

/** 只要普通的网页地址，带着用户名和密码的谁也不给 */
export function plainUrl(text: string): URL | null {
  if (text.length > MAX_URL_CHARS) return null
  try {
    const url = new URL(text)
    return /^https?:$/.test(url.protocol) && !url.username && !url.password ? url : null
  } catch {
    return null
  }
}

/** 分享出来的文字里常常还夹着歌名，取里面的第一个网址 */
export const urlInText = (text: string): URL | null =>
  plainUrl(/https?:\/\/[^\s<>"'，。！？、）】》]+/i.exec(text)?.[0] ?? '')

/** 写 `*` 等于要看用户贴的每一个链接，不算数 */
function claims(mod: InstalledMod, url: URL): boolean {
  const rules = mod.contributions.source?.linkHosts.slice(0, MAX_HOSTS) ?? []
  const port = url.port || (url.protocol === 'https:' ? '443' : '80')
  return rules.some(rule => rule.trim() !== '*' && ruleCovers(rule, url.hostname, port))
}

/** 几个模组都认时先问先装的 */
export const linkOwners = (mods: readonly InstalledMod[], url: URL): InstalledMod[] =>
  (isBuiltIn(url.hostname) ? [] : mods.filter(mod => offers(mod, 'open') && claims(mod, url)))
