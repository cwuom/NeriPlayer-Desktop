/** 着色器写得不对，或者用了这里没有的东西。说明会写进模组的日志 */
export class ShaderProblem extends Error {
  constructor(message: string, readonly line = 0) {
    super(line ? `line ${line}: ${message}` : message)
    this.name = 'ShaderProblem'
  }
}

export interface Token { kind: 'name' | 'int' | 'float' | 'mark' | 'end', text: string, line: number }

const NEXT = /\s+|\/\/[^\n]*|\/\*[\s\S]*?\*\/|([A-Za-z_]\w*)|((?:\d+\.\d*|\.\d+)(?:[eE][-+]?\d+)?|\d+[eE][-+]?\d+)|(\d+)|(\+\+|--|[-+*/<>=!]=|&&|\|\||\^\^|[-+*/%<>=!?:;,.(){}[\]&|^~])/y

function tokenOf(match: RegExpExecArray, line: number): Token | null {
  const [, name, float, int, mark] = match
  if (name) return { kind: 'name', text: name, line }
  if (float) return { kind: 'float', text: float, line }
  if (int) return { kind: 'int', text: int, line }
  return mark ? { kind: 'mark', text: mark, line } : null
}

const linesIn = (text: string): number => text.split('\n').length - 1

export function tokenize(source: string): Token[] {
  const tokens: Token[] = []
  let line = 1
  NEXT.lastIndex = 0
  for (let at = 0; at < source.length; at = NEXT.lastIndex) {
    const match = NEXT.exec(source)
    if (!match) throw new ShaderProblem(`unexpected character "${source[at]}"`, line)
    const token = tokenOf(match, line)
    if (token) tokens.push(token)
    line += linesIn(match[0])
  }
  tokens.push({ kind: 'end', text: 'end of shader', line })
  return tokens
}

/** 一个一个往后读 */
export class TokenReader {
  private at = 0

  constructor(private readonly tokens: readonly Token[]) {}

  get current(): Token {
    return this.tokens[this.at]
  }

  peek(distance = 1): Token {
    return this.tokens[Math.min(this.at + distance, this.tokens.length - 1)]
  }

  next(): Token {
    const token = this.current
    if (token.kind !== 'end') this.at++
    return token
  }

  is(...marks: string[]): boolean {
    return this.current.kind !== 'end' && marks.includes(this.current.text)
  }

  take(mark: string): boolean {
    const matches = this.is(mark)
    if (matches) this.at++
    return matches
  }

  expect(mark: string): Token {
    if (!this.is(mark)) this.fail(`expected "${mark}" before "${this.current.text}"`)
    return this.next()
  }

  name(): string {
    if (this.current.kind !== 'name') this.fail(`expected a name before "${this.current.text}"`)
    return this.next().text
  }

  fail(message: string): never {
    throw new ShaderProblem(message, this.current.line)
  }
}
