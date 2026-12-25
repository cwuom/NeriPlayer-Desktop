// 模组放在自己包里的图片，页面和弹窗里直接写路径，例如 `assets/cover.png`。
// 地址里带着内容的摘要，更新以后不会还显示旧的那张
import type { InstalledMod } from '../types'

const PICTURE = /\.(png|jpe?g|webp|gif|svg)$/i
const DIGEST_CHARS = 16

/** 自定义协议在 Windows 上写成 http://名字.localhost */
const schemeBase = (scheme: string): string =>
  (typeof navigator !== 'undefined' && /Windows/i.test(navigator.userAgent) ? `http://${scheme}.localhost` : `${scheme}://localhost`)

const cleanPath = (path: string): string => path.replace(/^(\.?\/)+/, '')

/** 不是这个模组包里的图片时是空文字 */
export function packedPicture(mod: InstalledMod, written: string): string {
  const path = cleanPath(written)
  if (!PICTURE.test(path) || !mod.files.includes(path)) return ''
  const parts = [mod.manifest.id, mod.sha256.slice(0, DIGEST_CHARS), ...path.split('/')]
  return `${schemeBase('neri-mod')}/${parts.map(encodeURIComponent).join('/')}`
}
