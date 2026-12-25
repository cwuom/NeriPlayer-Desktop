// 把一段文字画成二维码（ISO/IEC 18004，字节模式，纠错等级 L）。码的内容是登录凭据，不能交给网上的服务去画

/** 每一版一块里有几个纠错码字、一共分成几块，从版本 1 开始 */
const CHECK_WORDS = [
  7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28,
  28, 28, 30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
]
const BLOCKS = [
  1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8,
  8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25,
]
const MAX_VERSION = 40
const MASKS = [0, 1, 2, 3, 4, 5, 6, 7] as const

/** 一格一格的黑白，`dark[y * size + x]` 是 1 时画黑 */
export interface QrMatrix { size: number, dark: Uint8Array }

interface Drawing extends QrMatrix {
  /** 定位、校正和格式信息占着的格子，数据不能放 */
  fixed: Uint8Array
}

const sizeOf = (version: number): number => version * 4 + 17

/** 校正图形的中心坐标 */
function alignments(version: number): number[] {
  if (version === 1) return []
  const count = Math.floor(version / 7) + 2
  const last = sizeOf(version) - 7
  const step = version === 32 ? 26 : Math.ceil((last - 6) / (count * 2 - 2)) * 2
  return [6, ...Array.from({ length: count - 1 }, (_, index) => last - (count - 2 - index) * step)]
}

/** 能放数据和纠错的格子总数，除以 8 是码字数 */
function dataBits(version: number): number {
  const centers = alignments(version).length
  const aligned = centers ? (25 * centers - 10) * centers - 55 : 0
  return (16 * version + 128) * version + 64 - aligned - (version >= 7 ? 36 : 0)
}

const allWords = (version: number): number => Math.floor(dataBits(version) / 8)
const dataWords = (version: number): number => allWords(version) - CHECK_WORDS[version - 1] * BLOCKS[version - 1]
const countBits = (version: number): number => (version < 10 ? 8 : 16)

function versionFor(length: number): number {
  for (let version = 1; version <= MAX_VERSION; version++) {
    if (4 + countBits(version) + length * 8 <= dataWords(version) * 8) return version
  }
  throw new RangeError('the text is too long for a QR code')
}

// region 码字

/** 长度、内容，后面用固定的两个码字补满 */
function packWords(bytes: Uint8Array, version: number): number[] {
  const bits: number[] = []
  const push = (value: number, length: number) => {
    for (let index = length - 1; index >= 0; index--) bits.push(value >>> index & 1)
  }
  push(4, 4)
  push(bytes.length, countBits(version))
  bytes.forEach(byte => push(byte, 8))
  const capacity = dataWords(version)
  push(0, Math.min(4, capacity * 8 - bits.length))
  push(0, (8 - bits.length % 8) % 8)
  const words = Array.from({ length: bits.length / 8 }, (_, word) =>
    bits.slice(word * 8, word * 8 + 8).reduce((value, bit) => value << 1 | bit, 0))
  for (let pad = 0xEC; words.length < capacity; pad ^= 0xEC ^ 0x11) words.push(pad)
  return words
}

/** GF(256) 上的乘法 */
function multiply(left: number, right: number): number {
  let product = 0
  for (let bit = 7; bit >= 0; bit--) {
    product = product << 1 ^ (product >>> 7) * 0x11D
    product ^= (right >>> bit & 1) * left
  }
  return product
}

function divisorOf(degree: number): number[] {
  const divisor = Array<number>(degree).fill(0)
  divisor[degree - 1] = 1
  let root = 1
  for (let round = 0; round < degree; round++) {
    for (let index = 0; index < degree; index++) {
      divisor[index] = multiply(divisor[index], root) ^ (divisor[index + 1] ?? 0)
    }
    root = multiply(root, 2)
  }
  return divisor
}

function checksOf(data: readonly number[], divisor: readonly number[]): number[] {
  const rest = divisor.map(() => 0)
  for (const word of data) {
    const factor = word ^ (rest.shift() ?? 0)
    rest.push(0)
    divisor.forEach((value, index) => { rest[index] ^= multiply(value, factor) })
  }
  return rest
}

/** 各块轮流各出一个，前面几块可能少一个数据码字 */
function interleave(blocks: number[][]): number[] {
  const longest = Math.max(...blocks.map(block => block.length))
  return Array.from({ length: longest }, (_, index) => blocks.filter(block => index < block.length).map(block => block[index])).flat()
}

function withChecks(words: number[], version: number): number[] {
  const count = BLOCKS[version - 1]
  const divisor = divisorOf(CHECK_WORDS[version - 1])
  const short = Math.floor(words.length / count)
  const shortBlocks = count - words.length % count
  let at = 0
  const blocks = Array.from({ length: count }, (_, index) => {
    const start = at
    at += short + (index < shortBlocks ? 0 : 1)
    return words.slice(start, at)
  })
  return [...interleave(blocks), ...interleave(blocks.map(block => checksOf(block, divisor)))]
}

// endregion

// region 画格子

function put(drawing: Drawing, x: number, y: number, dark: boolean): void {
  if (x < 0 || y < 0 || x >= drawing.size || y >= drawing.size) return
  drawing.dark[y * drawing.size + x] = Number(dark)
  drawing.fixed[y * drawing.size + x] = 1
}

/** 一圈一圈的方块，`light` 是留白的那几圈离中心多远 */
function drawRings(drawing: Drawing, x: number, y: number, radius: number, light: readonly number[]): void {
  for (let dy = -radius; dy <= radius; dy++) {
    for (let dx = -radius; dx <= radius; dx++) put(drawing, x + dx, y + dy, !light.includes(Math.max(Math.abs(dx), Math.abs(dy))))
  }
}

function drawAlignments(drawing: Drawing, version: number): void {
  const centers = alignments(version)
  const last = centers.length - 1
  centers.forEach((x, column) => centers.forEach((y, row) => {
    const onFinder = !column && !row || !column && row === last || column === last && !row
    if (!onFinder) drawRings(drawing, x, y, 2, [1])
  }))
}

function drawVersion(drawing: Drawing, version: number): void {
  if (version < 7) return
  let rest = version
  for (let round = 0; round < 12; round++) rest = rest << 1 ^ (rest >>> 11) * 0x1F25
  const bits = version << 12 | rest
  for (let index = 0; index < 18; index++) {
    const [far, near] = [drawing.size - 11 + index % 3, Math.floor(index / 3)]
    put(drawing, far, near, !!(bits >>> index & 1))
    put(drawing, near, far, !!(bits >>> index & 1))
  }
}

function drawFormat(drawing: Drawing, mask: number): void {
  const data = 1 << 3 | mask
  let rest = data
  for (let round = 0; round < 10; round++) rest = rest << 1 ^ (rest >>> 9) * 0x537
  const bits = (data << 10 | rest) ^ 0x5412
  const { size } = drawing
  const line = [0, 1, 2, 3, 4, 5, 7, 8]
  for (let index = 0; index < 15; index++) {
    const dark = !!(bits >>> index & 1)
    // 同样的信息画两份：一份绕着左上角，一份分在另外两个角旁边
    if (index < 8) put(drawing, 8, line[index], dark)
    else put(drawing, index === 8 ? 7 : 14 - index, 8, dark)
    if (index < 8) put(drawing, size - 1 - index, 8, dark)
    else put(drawing, 8, size - 15 + index, dark)
  }
  put(drawing, 8, size - 8, true)
}

function drawFixed(version: number): Drawing {
  const size = sizeOf(version)
  const drawing: Drawing = { size, dark: new Uint8Array(size * size), fixed: new Uint8Array(size * size) }
  for (let index = 0; index < size; index++) {
    put(drawing, 6, index, index % 2 === 0)
    put(drawing, index, 6, index % 2 === 0)
  }
  for (const [x, y] of [[3, 3], [size - 4, 3], [3, size - 4]]) drawRings(drawing, x, y, 4, [2, 4])
  drawAlignments(drawing, version)
  drawFormat(drawing, 0)
  drawVersion(drawing, version)
  return drawing
}

/** 两列一组，从右下角开始上下来回，跳过竖着的那条定位线 */
function dataCells({ size, fixed }: Drawing): number[] {
  const cells: number[] = []
  let upward = true
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5
    for (let step = 0; step < size; step++) {
      const y = upward ? size - 1 - step : step
      cells.push(y * size + right, y * size + right - 1)
    }
    upward = !upward
  }
  return cells.filter(cell => !fixed[cell])
}

// endregion

const masked: Record<typeof MASKS[number], (x: number, y: number) => boolean> = {
  0: (x, y) => (x + y) % 2 === 0,
  1: (_, y) => y % 2 === 0,
  2: x => x % 3 === 0,
  3: (x, y) => (x + y) % 3 === 0,
  4: (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0,
  5: (x, y) => x * y % 2 + x * y % 3 === 0,
  6: (x, y) => (x * y % 2 + x * y % 3) % 2 === 0,
  7: (x, y) => ((x + y) % 2 + x * y % 3) % 2 === 0,
}

function applyMask(base: Drawing, mask: typeof MASKS[number]): Drawing {
  const drawing = { ...base, dark: base.dark.slice(), fixed: base.fixed.slice() }
  for (let cell = 0; cell < drawing.dark.length; cell++) {
    if (!drawing.fixed[cell]) drawing.dark[cell] ^= Number(masked[mask](cell % drawing.size, Math.floor(cell / drawing.size)))
  }
  drawFormat(drawing, mask)
  return drawing
}

// region 哪种掩码最好认

/** 一行里连着五个以上同色的，和长得像定位图形的 */
function linePenalty(line: string): number {
  const runs = line.match(/0{5,}|1{5,}/g) ?? []
  const lookalikes = line.match(/1011101(?=0000)|(?:0000)(?=1011101)/g) ?? []
  return runs.reduce((sum, run) => sum + run.length - 2, 0) + lookalikes.length * 40
}

function penaltyOf({ size, dark }: QrMatrix): number {
  const lines = Array.from({ length: size }, (_, at) => {
    const row = dark.subarray(at * size, at * size + size)
    const column = row.map((_, y) => dark[y * size + at])
    return linePenalty(row.join('')) + linePenalty(column.join(''))
  })
  let blocks = 0
  for (let cell = 0; cell < size * (size - 1); cell++) {
    const sum = dark[cell] + dark[cell + 1] + dark[cell + size] + dark[cell + size + 1]
    if (cell % size < size - 1 && sum % 4 === 0) blocks += 3
  }
  const share = dark.reduce((sum, value) => sum + value, 0) / dark.length
  return lines.reduce((sum, value) => sum + value, blocks) + Math.floor(Math.abs(share - 0.5) * 20) * 10
}

// endregion

/** 太长放不下时抛出 `RangeError` */
export function qrMatrix(text: string): QrMatrix {
  const bytes = new TextEncoder().encode(text)
  const version = versionFor(bytes.length)
  const base = drawFixed(version)
  const words = withChecks(packWords(bytes, version), version)
  dataCells(base).forEach((cell, index) => { base.dark[cell] = (words[index >>> 3] ?? 0) >>> 7 - (index & 7) & 1 })
  const drawings = MASKS.map(mask => applyMask(base, mask))
  const penalties = drawings.map(penaltyOf)
  const { size, dark } = drawings[penalties.indexOf(Math.min(...penalties))]
  return { size, dark }
}

/** 一条能放进 `<path>` 的路径，一格是一个单位 */
export function qrPath({ size, dark }: QrMatrix): string {
  const rows = Array.from({ length: size }, (_, y) => {
    const row = dark.subarray(y * size, y * size + size).join('')
    return [...row.matchAll(/1+/g)].map(run => `M${run.index} ${y}h${run[0].length}v1h-${run[0].length}z`).join('')
  })
  return rows.join('')
}
