// 歌单等 ID 可能是超出 JS 安全整数的 64 位整数。BigInt 要 Safari 14 才有，macOS 10.15 自带的更旧，
// 首页一排序就整页空白，所以按十进制字符串处理

/** 去掉多余的前导零；不是整数时返回 null */
export function normalizeDecimalId(value: string): string | null {
  const match = /^(-?)0*(\d+)$/.exec(value.trim())
  if (!match) return null
  return match[2] === '0' ? '0' : match[1] + match[2]
}

/** 按数值大小比较；认不出的排在最后，彼此按文本排 */
export function compareDecimalIds(left: string, right: string): number {
  const a = normalizeDecimalId(left)
  const b = normalizeDecimalId(right)
  if (a === null || b === null) return Number(a === null) - Number(b === null) || compareText(left, right)
  const negative = a.startsWith('-')
  if (negative !== b.startsWith('-')) return negative ? -1 : 1
  // 都是负数时绝对值大的在前
  const [low, high] = negative ? [b, a] : [a, b]
  return low.length - high.length || compareText(low, high)
}

/** 前 8 个字节按大端有符号 64 位整数转成十进制文本；DataView 自带的读取方法要 Safari 15 */
export function int64ToDecimal(bytes: Uint8Array): string {
  const negative = bytes[0] > 127
  // 十进制各位，低位在前；负数取反加一得到绝对值
  const digits = [0]
  for (let index = 0; index < 8; index++) {
    let carry = negative ? 255 - bytes[index] : bytes[index]
    if (negative && index === 7) carry += 1
    for (let place = 0; place < digits.length || carry > 0; place++) {
      const value = (digits[place] ?? 0) * 256 + carry
      digits[place] = value % 10
      carry = Math.floor(value / 10)
    }
  }
  return (negative ? '-' : '') + digits.reverse().join('')
}

function compareText(left: string, right: string): number {
  return left < right ? -1 : left > right ? 1 : 0
}
