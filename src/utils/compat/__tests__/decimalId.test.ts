import { describe, expect, it } from 'vitest'
import { compareDecimalIds, int64ToDecimal, normalizeDecimalId } from '@/utils/compat/decimalId'

describe('decimal ids', () => {
  it('normalizes integers the way BigInt prints them', () => {
    for (const id of ['0', '-0', '000', '7', '007', '-0042', '9223372036854775807', '-9223372036854775808', ' 12 ']) {
      expect(normalizeDecimalId(id)).toBe(BigInt(id).toString())
    }
    for (const id of ['', '-', '1.5', '1e3', 'VLabc', '0x10']) expect(normalizeDecimalId(id)).toBeNull()
  })

  it('orders ids beyond the safe integer range by value', () => {
    const ids = ['9007199254740993', '-9223372036854775808', '9007199254740992', '0', '-5', '-40', '10', '9', '0009']
    const byValue = (a: string, b: string) => (BigInt(a) < BigInt(b) ? -1 : BigInt(a) > BigInt(b) ? 1 : 0)
    for (const a of ids) {
      for (const b of ids) expect(Math.sign(compareDecimalIds(a, b)), `${a} vs ${b}`).toBe(byValue(a, b))
    }
  })

  it('reads signed 64-bit integers like DataView.getBigInt64', () => {
    const edges = ['0000000000000000', '0000000000000001', 'ffffffffffffffff', '7fffffffffffffff', '8000000000000000',
      '0020000000000001', 'ff00000000000000', '00000000000000ff', 'a1b2c3d4e5f60718', '123456789abcdef0']
    for (const hex of edges) {
      const bytes = Uint8Array.from(hex.match(/../g)!, byte => parseInt(byte, 16))
      expect(int64ToDecimal(bytes), hex).toBe(String(new DataView(bytes.buffer).getBigInt64(0)))
    }
  })

  it('keeps a stable order for ids that are not integers', () => {
    expect(['VLb', '3', 'VLa', '-1'].sort(compareDecimalIds)).toEqual(['-1', '3', 'VLa', 'VLb'])
  })
})
