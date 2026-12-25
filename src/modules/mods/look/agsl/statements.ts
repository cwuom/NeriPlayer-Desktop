import { coerced, ExpressionParser, type Value } from './expressions'
import type { ShaderType } from './types'

const PRECISIONS = ['highp', 'mediump', 'lowp']
const bare = (given: Value): string => given.inner ?? given.code

/** 函数里面的语句 */
export class StatementParser extends ExpressionParser {
  /** 正在读的函数返回什么 */
  protected result = 'void'

  block(): string {
    this.reader.expect('{')
    const lines: string[] = []
    while (!this.reader.take('}')) lines.push(this.statement())
    return `{\n${lines.join('\n')}\n}`
  }

  protected scopedBlock(): string {
    this.scope.enter()
    const code = this.block()
    this.scope.leave()
    return code
  }

  private statement(): string {
    if (this.reader.is('{')) return this.scopedBlock()
    if (this.reader.take(';')) return ';'
    if (this.reader.take('if')) return this.branch()
    if (this.reader.take('for')) return this.loop()
    if (this.reader.take('return')) return this.returned()
    if (this.reader.is('while', 'do', 'switch')) this.reader.fail(`${this.reader.current.text} is not available, use for`)
    if (this.reader.is('break', 'continue', 'discard')) return this.jump()
    return this.simple()
  }

  private jump(): string {
    const { text } = this.reader.next()
    this.reader.expect(';')
    return `${text};`
  }

  /** 声明，或者一个算式 */
  private simple(): string {
    if (this.startsDeclaration()) return this.declaration()
    const code = bare(this.sequence())
    this.reader.expect(';')
    return `${code};`
  }

  private branch(): string {
    this.reader.expect('(')
    const condition = bare(this.sequence())
    this.reader.expect(')')
    const yes = this.nested()
    return `if (${condition}) ${yes}${this.reader.take('else') ? ` else ${this.nested()}` : ''}`
  }

  private nested(): string {
    this.scope.enter()
    const code = this.statement()
    this.scope.leave()
    return code
  }

  private loop(): string {
    this.reader.expect('(')
    this.scope.enter()
    const start = this.reader.take(';') ? ';' : this.simple()
    const condition = this.reader.is(';') ? '' : bare(this.sequence())
    this.reader.expect(';')
    const step = this.reader.is(')') ? '' : bare(this.sequence())
    this.reader.expect(')')
    const body = this.nested()
    this.scope.leave()
    return `for (${start} ${condition}; ${step}) ${body}`
  }

  private returned(): string {
    if (this.reader.take(';')) return 'return;'
    const given = coerced(this.sequence(), this.result)
    this.reader.expect(';')
    return `return ${bare(given)};`
  }

  protected skipPrecision(): void {
    while (this.reader.is(...PRECISIONS)) this.reader.next()
  }

  private startsDeclaration(): boolean {
    if (this.reader.is('const', ...PRECISIONS)) return true
    const { kind, text } = this.reader.current
    const next = this.reader.peek()
    return kind === 'name' && this.typeNamed(text) !== undefined && (next.kind === 'name' || next.text === '[')
  }

  /** `float a = 1.0, b;`，连同最后的分号 */
  protected declaration(): string {
    const isConstant = this.reader.take('const')
    const type = this.typeName()
    const parts: string[] = []
    do parts.push(this.declared(type))
    while (this.reader.take(','))
    this.reader.expect(';')
    return `${isConstant ? 'const ' : ''}${type.name} ${parts.join(', ')};`
  }

  private declared(type: ShaderType): string {
    const name = this.reader.name()
    const own = this.arrayed(type)
    // 等号右边还看不见这个名字，里面同名的是外面那个
    const given = this.reader.take('=') ? ` = ${bare(coerced(this.expression(), own.name))}` : ''
    const code = this.scope.declare(name, own)
    return `${code}${own.length === undefined ? '' : `[${own.length}]`}${given}`
  }

  /** `float[3] a` 和 `float a[3]` 都行 */
  protected arrayed(type: ShaderType): ShaderType {
    if (!this.reader.take('[')) return type
    const length = bare(this.expression())
    this.reader.expect(']')
    return { name: type.name, length }
  }

  protected typeName(): ShaderType {
    this.skipPrecision()
    const name = this.reader.name()
    const known = this.typeNamed(name)
    if (!known) this.reader.fail(`${name} is not a type`)
    return this.arrayed({ name: known })
  }
}
