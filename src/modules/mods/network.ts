// 模组能不能访问一个网址，和后端的 NetworkRule 同一套规则。
// 封面地址交给 <img> 以前要当场判断，真正去取的时候后端还会再核对一次
import type { InstalledMod } from './types'

const LOCAL_NAME = /(^|\.)(localhost|local)$/

function localV4(host: string): boolean {
  const parts = /^(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(host)
  if (!parts) return false
  const [first, second] = [Number(parts[1]), Number(parts[2])]
  return first === 0 || first === 10 || first === 127 || first >= 224 && first < 240 || first === 255
    || first === 169 && second === 254 || first === 192 && second === 168
    || first === 172 && second >= 16 && second < 32 || first === 100 && second >= 64 && second < 128
}

function localV6(host: string): boolean {
  const address = /^\[(.+)\]$/.exec(host)?.[1]
  if (!address) return false
  return address === '::' || address === '::1' || /^(fd|ff|fe[89a-f])/.test(address) || address.startsWith('::ffff:')
}

const isLocalHost = (host: string): boolean => LOCAL_NAME.test(host) || localV4(host) || localV6(host)

function matches(rule: string, host: string, port: string): boolean {
  if (rule === '*') return true
  const pattern = /^(.*?)(?::(\d+))?$/.exec(rule.trim().toLowerCase())
  if (!pattern || pattern[2] && pattern[2] !== port) return false
  const name = pattern[1]
  return name.startsWith('*.') ? host.endsWith(name.slice(1)) : host === name
}

export function modMayVisit(mod: InstalledMod, address: string): boolean {
  let url: URL
  try {
    url = new URL(address)
  } catch {
    return false
  }
  if (url.protocol !== 'https:' && url.protocol !== 'http:') return false
  if (!mod.allowed.includes('network')) return false
  const host = url.hostname.toLowerCase().replace(/\.$/, '')
  const port = url.port || (url.protocol === 'https:' ? '443' : '80')
  if (isLocalHost(host) && !mod.allowed.includes('network.lan')) return false
  return [...mod.manifest.networkHosts, ...mod.serverHosts].some(rule => matches(rule, host, port))
}

const OWNER_MARK = '#neri-mod='

/** 封面归哪个模组。取的时候按它自己的联网范围来，不认识这个标记的旧版本照常显示 */
export const markModCover = (url: string, modId: string): string => `${url.split('#')[0]}${OWNER_MARK}${modId}`

/** 模组给的图片地址，不能用的是空文字 */
export const modPicture = (mod: InstalledMod, url: unknown): string =>
  typeof url === 'string' && modMayVisit(mod, url) ? markModCover(url, mod.manifest.id) : ''
