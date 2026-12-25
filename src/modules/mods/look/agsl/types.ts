// AGSL 的类型和 GLSL ES 1.00 的对应关系。电脑上统一用 highp，half 和 float 是一回事
export interface ShaderType {
  /** GLSL 里的名字 */
  name: string
  /** 数组有几个，不是数组时没有 */
  length?: string
}

const TYPES: Record<string, string> = { void: 'void', bool: 'bool', int: 'int', short: 'int', uint: 'int', ushort: 'int' }
for (const size of [2, 3, 4]) {
  for (const real of ['float', 'half']) {
    TYPES[real] = 'float'
    TYPES[`${real}${size}`] = `vec${size}`
    TYPES[`${real}${size}x${size}`] = `mat${size}`
  }
  for (const whole of ['int', 'short', 'uint', 'ushort']) TYPES[`${whole}${size}`] = `ivec${size}`
  TYPES[`bool${size}`] = `bvec${size}`
  for (const own of ['vec', 'ivec', 'bvec', 'mat']) TYPES[`${own}${size}`] = `${own}${size}`
}
const KNOWN = new Map(Object.entries(TYPES))

export const typeNamed = (name: string): string | undefined => KNOWN.get(name)

const VECTOR = /^([ib]?)vec([234])$/

/** 有几个分量。单个数是 1，矩阵和结构是 0 */
export function widthOf(type: string): number {
  if (type === 'float' || type === 'int' || type === 'bool') return 1
  return Number(VECTOR.exec(type)?.[2] ?? 0)
}

const SCALARS: Record<string, string> = { '': 'float', i: 'int', b: 'bool' }
const VECTORS: Record<string, string> = { float: 'vec', int: 'ivec', bool: 'bvec' }

/** 一个分量是什么 */
export function scalarOf(type: string): string {
  const match = VECTOR.exec(type)
  return match ? SCALARS[match[1]] : type
}

export const vectorOf = (scalar: string, width: number): string => (width === 1 ? scalar : `${VECTORS[scalar]}${width}`)

export const isMatrix = (type: string): boolean => type.startsWith('mat')
export const isReal = (type: string): boolean => isMatrix(type) || scalarOf(type) === 'float'
export const isInteger = (type: string): boolean => scalarOf(type) === 'int'

/** 下标取出来的是什么 */
export function elementOf({ name, length }: ShaderType): string {
  if (length !== undefined) return name
  return isMatrix(name) ? `vec${name.slice(3)}` : scalarOf(name)
}
