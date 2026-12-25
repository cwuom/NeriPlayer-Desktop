// AGSL 自带的函数。大多和 GLSL 同名同义，少数几个 GLSL 没有的在这里补上
import { widthOf } from './types'

/** 返回什么类型：shape 和参数里的向量一样，其余是写明的类型 */
const RESULTS: Record<string, string> = {
  length: 'float', distance: 'float', dot: 'float', cross: 'vec3', any: 'bool', all: 'bool',
  unpremul: 'vec4', toLinearSrgb: 'vec3', fromLinearSrgb: 'vec3',
}
const SHAPED = ('radians degrees sin cos tan asin acos atan pow exp log exp2 log2 sqrt inversesqrt abs sign floor ceil fract mod '
  + 'min max clamp saturate mix step smoothstep normalize faceforward reflect refract matrixCompMult inverse').split(' ')
const COMPARING = ['lessThan', 'lessThanEqual', 'greaterThan', 'greaterThanEqual', 'equal', 'notEqual']
/** 参数里的整数不用变成浮点数 */
const KEEPS_INTEGERS = new Set([...COMPARING, 'any', 'all', 'not'])

for (const name of SHAPED) RESULTS[name] = 'shape'
for (const name of COMPARING) RESULTS[name] = 'compared'
RESULTS.not = 'compared'
const KNOWN = new Map(Object.entries(RESULTS))

export const isBuiltin = (name: string): boolean => KNOWN.has(name)
export const takesReals = (name: string): boolean => !KEEPS_INTEGERS.has(name)

export function builtinResult(name: string, args: readonly string[]): string {
  const result = KNOWN.get(name)
  if (result === 'shape') return args.find(type => widthOf(type) !== 1) ?? 'float'
  if (result === 'compared') return `bvec${widthOf(args[0] ?? 'vec2')}`
  return result ?? 'float'
}

const SHAPES = ['float', 'vec2', 'vec3', 'vec4']
const each = (write: (type: string) => string): string => SHAPES.map(write).join('\n')

const curve = (type: string, edge: string): string =>
  `${type} neri_smoothstep(${edge} a, ${edge} b, ${type} x) { ${type} t = clamp((x - a) / (b - a), 0.0, 1.0); return t * t * (3.0 - 2.0 * t); }`

const INVERSE = `mat2 neri_inverse(mat2 m) {
  return mat2(m[1][1], -m[0][1], -m[1][0], m[0][0]) / (m[0][0] * m[1][1] - m[0][1] * m[1][0]);
}
mat3 neri_inverse(mat3 m) {
  vec3 a = cross(m[1], m[2]);
  vec3 b = cross(m[2], m[0]);
  vec3 c = cross(m[0], m[1]);
  float d = 1.0 / dot(m[2], c);
  return mat3(a.x, b.x, c.x, a.y, b.y, c.y, a.z, b.z, c.z) * d;
}`

const CURVES = `vec3 neri_toLinearSrgb(vec3 c) {
  return mix(c / 12.92, pow((max(c, 0.0) + 0.055) / 1.055, vec3(2.4)), step(vec3(0.04045), c));
}
vec3 neri_fromLinearSrgb(vec3 c) {
  return mix(c * 12.92, 1.055 * pow(max(c, 0.0), vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), c));
}`

/** 用到才放进着色器里。GLSL 说 smoothstep 的两个边界不能反着写，手机上可以，所以自己算 */
const PATCHES = new Map<string, string>([
  ['saturate', each(type => `${type} neri_saturate(${type} x) { return clamp(x, 0.0, 1.0); }`)],
  ['smoothstep', `${each(type => curve(type, 'float'))}\n${SHAPES.slice(1).map(type => curve(type, type)).join('\n')}`],
  ['inverse', INVERSE],
  ['unpremul', 'vec4 neri_unpremul(vec4 c) { return vec4(c.rgb / max(c.a, 0.0001), c.a); }'],
  ['toLinearSrgb', CURVES],
  ['fromLinearSrgb', CURVES],
])

export const patchOf = (name: string): string | undefined => PATCHES.get(name)
