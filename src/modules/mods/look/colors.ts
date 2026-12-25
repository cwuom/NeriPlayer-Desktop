// 模组写的颜色：#RRGGBB 或 #AARRGGBB
const PATTERN = /^#([0-9a-f]{6}|[0-9a-f]{8})$/i

/** 红绿蓝透明度，都是 0 到 1。写错时是 null */
export function parseModColor(text: string): [number, number, number, number] | null {
  const digits = PATTERN.exec(text.trim())?.[1]
  if (!digits) return null
  const value = Number.parseInt(digits, 16)
  const alpha = digits.length === 6 ? 255 : Math.floor(value / 0x1000000)
  return [(value >> 16 & 255) / 255, (value >> 8 & 255) / 255, (value & 255) / 255, alpha / 255]
}

/** 样式里能直接用的写法 */
export function modColorToCss(text: string): string | null {
  const color = parseModColor(text)
  if (!color) return null
  const [red, green, blue] = color.map(part => Math.round(part * 255))
  return `rgba(${red}, ${green}, ${blue}, ${Number(color[3].toFixed(3))})`
}
