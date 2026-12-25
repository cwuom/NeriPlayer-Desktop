import { describe, expect, it } from 'vitest'
import { qrMatrix, qrPath } from '../qr'

function rowsOf(text: string): string[] {
  const { size, dark } = qrMatrix(text)
  return Array.from({ length: size }, (_, y) => Array.from(dark.subarray(y * size, (y + 1) * size), Number).join(''))
}

const digest = (rows: string[]): number =>
  [...rows.join('')].reduce((hash, cell) => (hash * 31 + cell.charCodeAt(0)) % 4_294_967_296, 0)

describe('login codes', () => {
  // 这些图案都用系统自带的识别器扫过，读出来和原文一样
  it.each([
    ['a', 21, 1_519_794_746],
    ['https://example.com/login?key=abc123', 29, 2_070_939_836],
    ['扫码登录 你好 🎵', 25, 765_467_128],
    ['x'.repeat(100), 37, 593_246_328],
    [`https://q.example.com/${'ab1Z-'.repeat(60)}`, 65, 4_056_316_731],
    ['k'.repeat(400), 69, 1_205_166_509],
    ['z9'.repeat(700), 125, 2_192_079_202],
    ['n'.repeat(1_200), 117, 3_674_012_796],
    ['m'.repeat(2_953), 177, 1_290_783_689],
  ])('draws a code that scanners can read', (text, size, expected) => {
    const rows = rowsOf(text)
    expect(rows).toHaveLength(size)
    expect(digest(rows)).toBe(expected)
  })

  it('refuses a text that does not fit', () => {
    expect(() => qrMatrix('m'.repeat(2_954))).toThrow()
  })

  it('draws every dark cell once', () => {
    const matrix = qrMatrix('a')
    const drawn = [...qrPath(matrix).matchAll(/h(\d+)/g)].reduce((sum, [, width]) => sum + Number(width), 0)
    expect(drawn).toBe(rowsOf('a').join('').split('1').length - 1)
  })
})
