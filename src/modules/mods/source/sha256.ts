// 同步的 SHA-256。缓存键要当场算出来，crypto.subtle 只有异步的
const primes = (count: number): number[] => {
  const found: number[] = []
  for (let value = 2; found.length < count; value++) {
    if (found.every(prime => value % prime)) found.push(value)
  }
  return found
}

const fraction = (value: number): number => ((value - Math.floor(value)) * 0x100000000) | 0
const PRIMES = primes(64)
const ROUND = PRIMES.map(prime => fraction(Math.cbrt(prime)))
const START = PRIMES.slice(0, 8).map(prime => fraction(Math.sqrt(prime)))

const rotate = (value: number, bits: number): number => (value >>> bits) | (value << (32 - bits))

function padded(bytes: Uint8Array): DataView {
  const view = new DataView(new ArrayBuffer((bytes.length + 72) >> 6 << 6))
  new Uint8Array(view.buffer).set(bytes)
  view.setUint8(bytes.length, 0x80)
  view.setUint32(view.byteLength - 8, Math.floor(bytes.length / 0x20000000))
  view.setUint32(view.byteLength - 4, bytes.length << 3)
  return view
}

function schedule(view: DataView, offset: number): Int32Array {
  const words = new Int32Array(64)
  for (let index = 0; index < 16; index++) words[index] = view.getInt32(offset + index * 4)
  for (let index = 16; index < 64; index++) {
    const [low, high] = [words[index - 15], words[index - 2]]
    words[index] = words[index - 16] + (rotate(low, 7) ^ rotate(low, 18) ^ (low >>> 3))
      + words[index - 7] + (rotate(high, 17) ^ rotate(high, 19) ^ (high >>> 10))
  }
  return words
}

function mix(state: number[], words: Int32Array): number[] {
  let [a, b, c, d, e, f, g, h] = state
  for (let index = 0; index < 64; index++) {
    const first = (h + (rotate(e, 6) ^ rotate(e, 11) ^ rotate(e, 25)) + ((e & f) ^ (~e & g)) + ROUND[index] + words[index]) | 0
    const second = ((rotate(a, 2) ^ rotate(a, 13) ^ rotate(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) | 0
    ;[a, b, c, d, e, f, g, h] = [(first + second) | 0, a, b, c, (d + first) | 0, e, f, g]
  }
  return [a, b, c, d, e, f, g, h].map((value, index) => (value + state[index]) | 0)
}

export function sha256Hex(text: string): string {
  const view = padded(new TextEncoder().encode(text))
  let state = START
  for (let offset = 0; offset < view.byteLength; offset += 64) state = mix(state, schedule(view, offset))
  return state.map(value => (value >>> 0).toString(16).padStart(8, '0')).join('')
}
