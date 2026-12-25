import type { ShaderType } from './types'

export interface ShaderFunction { params: ShaderType[], result: string }
export interface Variable { type: ShaderType, code: string }

/** 着色器自己起的名字都加上前缀，不会和 GLSL 的保留字、自带函数撞上 */
export const renamed = (name: string): string => `m_${name}`.replace(/__+/g, '_x_')

/** 名字在哪里声明的、是什么类型 */
export class ShaderScope {
  private readonly blocks: Map<string, Variable>[] = [new Map()]
  readonly functions = new Map<string, ShaderFunction[]>()
  readonly structs = new Map<string, Map<string, ShaderType>>()
  /** `uniform shader` 声明的图 */
  readonly children = new Set<string>()
  /** 用到了哪些要自己补上的函数 */
  readonly patches = new Set<string>()

  enter(): void {
    this.blocks.push(new Map())
  }

  leave(): void {
    this.blocks.pop()
  }

  declare(name: string, type: ShaderType): string {
    const code = renamed(name)
    this.blocks[this.blocks.length - 1].set(name, { type, code })
    return code
  }

  find(name: string): Variable | undefined {
    for (let depth = this.blocks.length - 1; depth >= 0; depth--) {
      const variable = this.blocks[depth].get(name)
      if (variable) return variable
    }
    return undefined
  }

  define(name: string, definition: ShaderFunction): void {
    this.functions.set(name, [...this.functions.get(name) ?? [], definition])
  }
}
