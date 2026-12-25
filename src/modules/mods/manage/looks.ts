// 模组在列表里的样子。清单里的颜色只取色相，深浅跟着主题走，和其他模组放在一起才整齐
import type { ModIcon, ModManifest } from '../types'

const HUES = 360
const HASH_STEP = 2_654_435_761

/** 和 Kotlin 的 String.hashCode 一样，两边同一个模组是同一种颜色 */
function hashOf(text: string): number {
  let hash = 0
  for (let index = 0; index < text.length; index++) hash = Math.imul(hash, 31) + text.charCodeAt(index) | 0
  return hash
}

function hueOfColor(color: string): number | null {
  const digits = /^#(?:[0-9a-f]{2})?([0-9a-f]{6})$/i.exec(color.trim())?.[1]
  if (!digits) return null
  const [red, green, blue] = [0, 2, 4].map(at => parseInt(digits.slice(at, at + 2), 16))
  const [high, spread] = [Math.max(red, green, blue), Math.max(red, green, blue) - Math.min(red, green, blue)]
  if (!spread) return 0
  const sector = high === red ? (green - blue) / spread : high === green ? (blue - red) / spread + 2 : (red - green) / spread + 4
  return (sector * 60 + HUES) % HUES
}

export const modHue = ({ id, color }: Pick<ModManifest, 'id' | 'color'>): number =>
  hueOfColor(color) ?? Math.abs(hashOf(id)) % HUES * (HASH_STEP % HUES) % HUES

/** 没有图标时用名字的第一个字 */
export const modInitial = (name: string): string => /[\p{L}\p{N}]/u.exec(name)?.[0].toUpperCase() ?? '♪'

/** 清单里 `@icon` 的内容：一条填充的路径，或者 `stroke=2` 加一条只描边的路径 */
export function manifestIcon(text: string): ModIcon | null {
  const path = /^stroke=(\d+(?:\.\d+)?) (.+)$/.exec(text)
  const shape = path?.[2] ?? text
  if (!/^\s*[Mm][\d\s.,+\-MmZzLlHhVvCcSsQqTtAaEe]+$/.test(shape)) return null
  const base = { path: shape, alpha: 1, x: 0, y: 0, scale: 1, rotate: 0 }
  return { layers: [path ? { ...base, stroke: Number(path[1]), evenOdd: false } : { ...base, evenOdd: true }] }
}

/** 作者、版本，都没写时是标识 */
export const modByline = ({ author, version, kind, id }: ModManifest, lx: string): string =>
  [author, version, kind === 'lx' ? lx : ''].filter(Boolean).join(' · ') || id
