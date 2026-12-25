/**
 * 把手机上的着色器（AGSL）翻译成网页能用的 GLSL ES 1.00
 *
 * 两种语言的规则几乎一样，差别在类型的名字、整数和浮点数能不能混着写、怎么取图里的一个点。
 * 所以真的读懂每个算式的类型，而不是只替换文字：写错的地方能说出在第几行，变量也不会和保留字撞名
 */
import type { UniformSizes } from '../uniforms'
import { patchOf } from './builtins'
import { renamed, ShaderScope } from './scope'
import { StatementParser } from './statements'
import { ShaderProblem, TokenReader, tokenize } from './tokens'
import { scalarOf, widthOf, type ShaderType } from './types'

export interface TranslatedShader {
  /** 片元着色器的全文 */
  source: string
  /** 能给值的 uniform 各有几个浮点数 */
  uniforms: UniformSizes
  /** 用到了哪些图 */
  children: readonly string[]
}

/** GLSL 里的名字 */
export const uniformName = renamed
export const childName = (name: string): string => `neri_child_${name}`
export const SIZE_UNIFORM = 'neri_size'

/** 应用能提供的图。单位都是图里的点，图外面的规则和手机上一样 */
const CHILD_READS = new Map<string, (texture: string) => string>([
  // 封面以外是透明的
  ['image', texture => `vec2 at = p / ${SIZE_UNIFORM};
  float inside = step(0.0, min(at.x, at.y)) * step(max(at.x, at.y), 1.0);
  return texture2D(${texture}, at) * inside;`],
  ['spectrum', texture => `return texture2D(${texture}, vec2(p.x / 64.0, 0.5));`],
  ['waveform', texture => `return texture2D(${texture}, vec2(p.x / 128.0, 0.5));`],
])

function childCode(name: string): string {
  const read = CHILD_READS.get(name)
  if (!read) return `vec4 neri_eval_${name}(vec2 p) { return vec4(0.0); }`
  return `uniform sampler2D ${childName(name)};\nvec4 neri_eval_${name}(vec2 p) {\n  ${read(childName(name))}\n}`
}

class ShaderParser extends StatementParser {
  readonly uniforms: Record<string, number> = {}
  private hasMain = false

  shader(): string[] {
    const parts: string[] = []
    while (this.reader.current.kind !== 'end') parts.push(this.global())
    if (!this.hasMain) throw new ShaderProblem('the shader needs half4 main(float2 position)')
    return parts
  }

  private global(): string {
    if (this.reader.take(';')) return ''
    if (this.reader.is('precision')) return this.skipped()
    this.skipLayout()
    if (this.reader.take('uniform')) return this.uniform()
    if (this.reader.take('struct')) return this.struct()
    if (this.reader.is('const')) return this.declaration()
    return this.definition()
  }

  /** 精度统一由应用来写 */
  private skipped(): string {
    while (!this.reader.take(';')) {
      if (this.reader.next().kind === 'end') this.reader.fail('expected ";"')
    }
    return ''
  }

  /** `layout(color)` 说的是手机屏幕的色域，网页里的颜色本来就是 sRGB */
  private skipLayout(): void {
    if (!this.reader.take('layout')) return
    this.reader.expect('(')
    while (!this.reader.take(')')) this.reader.name()
  }

  private uniform(): string {
    if (this.reader.take('shader')) return this.children()
    const type = this.typeName()
    const names: string[] = []
    do names.push(this.uniformNamed(type))
    while (this.reader.take(','))
    this.reader.expect(';')
    return `uniform ${type.name} ${names.join(', ')};`
  }

  private children(): string {
    do this.scope.children.add(this.reader.name())
    while (this.reader.take(','))
    this.reader.expect(';')
    return ''
  }

  private uniformNamed(type: ShaderType): string {
    const name = this.reader.name()
    const own = this.arrayed(type)
    if (own.length === undefined && scalarOf(own.name) === 'float') this.uniforms[name] = widthOf(own.name)
    return `${this.scope.declare(name, own)}${own.length === undefined ? '' : `[${own.length}]`}`
  }

  private struct(): string {
    const name = renamed(this.reader.name())
    const fields = new Map<string, ShaderType>()
    const lines: string[] = []
    this.reader.expect('{')
    while (!this.reader.take('}')) {
      const type = this.typeName()
      const field = this.reader.name()
      const own = this.arrayed(type)
      this.reader.expect(';')
      fields.set(field, own)
      lines.push(`${own.name} ${renamed(field)}${own.length === undefined ? '' : `[${own.length}]`};`)
    }
    this.reader.expect(';')
    this.scope.structs.set(name, fields)
    return `struct ${name} {\n${lines.join('\n')}\n};`
  }

  private definition(): string {
    const { name: result } = this.typeName()
    const name = this.reader.name()
    this.reader.expect('(')
    this.scope.enter()
    const params = this.params()
    this.checkMain(name, result, params.types)
    this.scope.define(name, { params: params.types, result })
    this.result = result
    const head = `${result} ${renamed(name)}(${params.code})`
    const code = this.reader.take(';') ? `${head};` : `${head} ${this.block()}`
    this.scope.leave()
    return code
  }

  private checkMain(name: string, result: string, params: readonly ShaderType[]): void {
    if (name !== 'main') return
    if (result !== 'vec4' || params.length !== 1 || params[0].name !== 'vec2') {
      this.reader.fail('main must be half4 main(float2 position)')
    }
    this.hasMain = true
  }

  private params(): { code: string, types: ShaderType[] } {
    const types: ShaderType[] = []
    const codes: string[] = []
    if (this.reader.is('void')) this.reader.next()
    while (!this.reader.take(')')) {
      if (types.length) this.reader.expect(',')
      const direction = this.reader.is('in', 'out', 'inout', 'const') ? `${this.reader.next().text} ` : ''
      const type = this.typeName()
      const name = this.reader.name()
      const own = this.arrayed(type)
      types.push(own)
      codes.push(`${direction}${own.name} ${this.scope.declare(name, own)}${own.length === undefined ? '' : `[${own.length}]`}`)
    }
    return { code: codes.join(', '), types }
  }
}

/** 写错时抛 ShaderProblem */
export function translateShader(shader: string): TranslatedShader {
  const scope = new ShaderScope()
  const parser = new ShaderParser(new TokenReader(tokenize(shader)), scope)
  const body = parser.shader().filter(Boolean)
  const children = [...scope.children]
  const patches = new Set([...scope.patches].map(name => patchOf(name)))
  return {
    source: [
      'precision highp float;', 'precision highp int;', `uniform vec2 ${SIZE_UNIFORM};`,
      ...children.map(childCode), ...patches, ...body,
      // 手机上的坐标从左上角开始，网页从左下角开始
      `void main() {\n  gl_FragColor = clamp(${renamed('main')}(vec2(gl_FragCoord.x, ${SIZE_UNIFORM}.y - gl_FragCoord.y)), 0.0, 1.0);\n}`,
    ].join('\n'),
    uniforms: parser.uniforms,
    children,
  }
}
