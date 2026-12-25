/** 只用来在这台设备上认出同一首歌，编号里看不出文件在哪里 */
export function digest(text: string): string {
  const parts = [0x9e3779b9, 0x85ebca6b, 0xc2b2ae35, 0x27d4eb2f]
  for (let index = 0; index < text.length; index++) {
    const code = text.charCodeAt(index)
    for (let part = 0; part < parts.length; part++) {
      parts[part] = Math.imul(parts[part] ^ code, 0x01000193 + part * 0x3d4d51c2 | 1)
      parts[part] ^= parts[part] >>> 15
    }
  }
  return parts.map(part => (part >>> 0).toString(16).padStart(8, '0')).join('')
}
