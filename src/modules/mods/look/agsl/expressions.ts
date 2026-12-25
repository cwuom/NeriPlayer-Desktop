import { builtinResult, isBuiltin, patchOf, takesReals } from './builtins'
import { renamed, type ShaderFunction, type ShaderScope } from './scope'
import type { TokenReader } from './tokens'
import {
  elementOf, isInteger, isMatrix, isReal, scalarOf, typeNamed, vectorOf, widthOf, type ShaderType,
} from './types'

/** 翻译好的一段。`inner` 是最外层没有括号的写法，单独成句时用 */
export interface Value { code: string, type: ShaderType, inner?: string }

const LEVELS: Record<string, number> = {
  '||': 1, '^^': 2, '&&': 3, '==': 4, '!=': 4, '<': 5, '>': 5, '<=': 5, '>=': 5, '+': 6, '-': 6, '*': 7, '/': 7,
}
const MISSING = ['%', '&', '|', '^', '~']
const ASSIGNING = ['=', '+=', '-=', '*=', '/=']
const SWIZZLE = /^(?:[xyzw01]{1,4}|[rgba01]{1,4}|[stpq01]{1,4})$/
const LONE = /^[xrs01]+$/

const value = (code: string, name: string): Value => ({ code, type: { name } })
const wrapped = (inner: string, name: string): Value => ({ code: `(${inner})`, type: { name }, inner })

/** 整数放到要浮点数的地方时换一换，GLSL 不会自己换 */
export function coerced(given: Value, wanted: string): Value {
  if (!isReal(wanted) || !isInteger(given.type.name)) return given
  if (/^\d+$/.test(given.code)) return value(`${given.code}.0`, 'float')
  const name = vectorOf('float', widthOf(given.type.name))
  return value(`${name}(${given.inner ?? given.code})`, name)
}

/** 两边一个是矩阵一个是向量时，算出来的是向量 */
function productType(left: string, right: string): string {
  if (isMatrix(left) !== isMatrix(right)) {
    const other = isMatrix(left) ? right : left
    return widthOf(other) > 1 ? other : isMatrix(left) ? left : right
  }
  return widthOf(left) === 1 ? right : left
}

export class ExpressionParser {
  constructor(protected readonly reader: TokenReader, protected readonly scope: ShaderScope) {}

  /** 逗号隔开的几个，只在 for 里用得上 */
  sequence(): Value {
    let first = this.expression()
    while (this.reader.take(',')) {
      const next = this.expression()
      first = { code: `(${first.code}, ${next.code})`, type: next.type, inner: `${first.inner ?? first.code}, ${next.inner ?? next.code}` }
    }
    return first
  }

  expression(): Value {
    const target = this.choice()
    if (!this.reader.is(...ASSIGNING)) return target
    const mark = this.reader.next().text
    const given = coerced(this.expression(), target.type.name)
    return { code: `(${target.code} ${mark} ${given.code})`, type: target.type, inner: `${target.code} ${mark} ${given.inner ?? given.code}` }
  }

  private choice(): Value {
    const condition = this.binary(1)
    if (!this.reader.take('?')) return condition
    const first = this.expression()
    this.reader.expect(':')
    const second = this.expression()
    const yes = coerced(first, second.type.name)
    const no = coerced(second, first.type.name)
    return wrapped(`${condition.code} ? ${yes.code} : ${no.code}`, yes.type.name)
  }

  private binary(level: number): Value {
    let left = this.unary()
    for (;;) {
      const mark = this.reader.current.text
      if (this.reader.is(...MISSING)) this.reader.fail(`operator ${mark} is not available`)
      const own = this.reader.current.kind === 'mark' ? LEVELS[mark] ?? 0 : 0
      if (own < level || own === 0) return left
      this.reader.next()
      left = this.joined(left, mark, this.binary(own + 1))
    }
  }

  private joined(first: Value, mark: string, second: Value): Value {
    const left = coerced(first, second.type.name)
    const right = coerced(second, first.type.name)
    const result = LEVELS[mark] <= 5 ? 'bool' : productType(left.type.name, right.type.name)
    return wrapped(`${left.code} ${mark} ${right.code}`, result)
  }

  private unary(): Value {
    if (!this.reader.is('-', '+', '!', '++', '--')) return this.postfix(this.primary())
    const mark = this.reader.next().text
    const target = this.unary()
    return { ...target, code: `(${mark}${target.code})`, inner: `${mark}${target.code}` }
  }

  private postfix(start: Value): Value {
    let target = start
    for (;;) {
      if (this.reader.take('.')) target = this.member(target)
      else if (this.reader.take('[')) target = this.indexed(target)
      else if (this.reader.is('++', '--')) target = { ...target, code: `${target.code}${this.reader.next().text}` }
      else return target
    }
  }

  private indexed(target: Value): Value {
    const index = this.expression()
    this.reader.expect(']')
    return value(`${target.code}[${index.inner ?? index.code}]`, elementOf(target.type))
  }

  private member(target: Value): Value {
    const name = this.reader.name()
    if (target.type.name === 'shader') return this.evaluated(target, name)
    const field = this.scope.structs.get(target.type.name)?.get(name)
    if (field) return { code: `${target.code}.${renamed(name)}`, type: field }
    return this.swizzled(target, name)
  }

  private evaluated(target: Value, name: string): Value {
    if (name !== 'eval') this.reader.fail(`shader inputs only have eval, not ${name}`)
    this.reader.expect('(')
    const [place, ...rest] = this.values()
    if (rest.length || place?.type.name !== 'vec2') this.reader.fail('eval takes one float2')
    return value(`${target.code}(${place.inner ?? place.code})`, 'vec4')
  }

  private swizzled(target: Value, name: string): Value {
    const width = widthOf(target.type.name)
    if (!width || !SWIZZLE.test(name) || (width === 1 && !LONE.test(name))) {
      this.reader.fail(`${target.type.name} has no field ${name}`)
    }
    const type = vectorOf(scalarOf(target.type.name), name.length)
    if (width > 1 && !/[01]/.test(name)) return value(`${target.code}.${name}`, type)
    const parts = [...name].map(part => {
      if (part === '0' || part === '1') return `${part}.0`
      return width === 1 ? target.code : `${target.code}.${part}`
    })
    return value(`${type}(${parts.join(', ')})`, type)
  }

  private primary(): Value {
    const token = this.reader.current
    if (token.kind === 'int' || token.kind === 'float') return value(this.reader.next().text, token.kind)
    if (this.reader.take('(')) {
      const inside = this.sequence()
      this.reader.expect(')')
      return inside.inner ? inside : { ...inside, code: `(${inside.code})` }
    }
    return this.named(this.reader.name())
  }

  private named(name: string): Value {
    if (name === 'true' || name === 'false') return value(name, 'bool')
    if (this.reader.take('(')) return this.called(name)
    if (this.scope.children.has(name)) return value(`neri_eval_${name}`, 'shader')
    const variable = this.scope.find(name)
    if (!variable) this.reader.fail(`${name} is not declared`)
    return { code: variable.code, type: variable.type }
  }

  private called(name: string): Value {
    const args = this.values()
    const type = this.typeNamed(name)
    if (type) return value(`${type}(${args.map(arg => arg.inner ?? arg.code).join(', ')})`, type)
    const own = this.scope.functions.get(name)
    if (own) return this.ownCall(name, own, args)
    if (!isBuiltin(name)) this.reader.fail(`there is no function ${name}`)
    return this.builtinCall(name, args)
  }

  private builtinCall(name: string, given: readonly Value[]): Value {
    const args = takesReals(name) ? given.map(arg => coerced(arg, 'float')) : given
    const isPatched = patchOf(name) !== undefined
    if (isPatched) this.scope.patches.add(name)
    const result = builtinResult(name, args.map(arg => arg.type.name))
    return value(`${isPatched ? 'neri_' : ''}${name}(${args.map(arg => arg.inner ?? arg.code).join(', ')})`, result)
  }

  private ownCall(name: string, choices: readonly ShaderFunction[], given: readonly Value[]): Value {
    const possible = choices.filter(choice => choice.params.length === given.length)
    const fits = (choice: ShaderFunction): boolean =>
      choice.params.every((param, index) => coerced(given[index], param.name).type.name === param.name)
    const exact = possible.find(choice => choice.params.every((param, index) => given[index].type.name === param.name))
    const chosen = exact ?? possible.find(fits)
    if (!chosen) this.reader.fail(`${name} does not take (${given.map(arg => arg.type.name).join(', ')})`)
    const args = given.map((arg, index) => coerced(arg, chosen.params[index].name))
    return value(`${renamed(name)}(${args.map(arg => arg.inner ?? arg.code).join(', ')})`, chosen.result)
  }

  /** 一直读到右括号 */
  private values(): Value[] {
    const args: Value[] = []
    if (this.reader.take(')')) return args
    do args.push(this.expression())
    while (this.reader.take(','))
    this.reader.expect(')')
    return args
  }

  /** 自带的类型，或者前面声明过的结构 */
  protected typeNamed(name: string): string | undefined {
    if (this.scope.structs.has(renamed(name))) return renamed(name)
    return typeNamed(name)
  }
}
