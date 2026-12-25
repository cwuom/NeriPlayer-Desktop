// 测试里要用到的纯逻辑模块照源文件加载，连同它们引用的模块一起，不另写一份假的。
// 碰到 vue、Tauri 这些包，只用测试给的替身，没有给就报错
import { existsSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

const root = fileURLToPath(new URL('../src/', import.meta.url))
const fileOf = name => {
  const base = path.join(root, name.slice(2))
  return existsSync(`${base}.ts`) ? `${base}.ts` : path.join(base, 'index.ts')
}
/** 相对路径也换成 `@/` 开头的，同一个模块只有一个名字 */
const nameOf = (specifier, from) =>
  (specifier.startsWith('.') ? `@/${path.relative(root, path.resolve(path.dirname(fileOf(from)), specifier))}` : specifier)

const transpile = (source, module) => ts.transpileModule(source, {
  compilerOptions: { module, target: ts.ScriptTarget.ES2022 },
}).outputText
const read = name => readFileSync(fileOf(name), 'utf8')
const missing = name => { throw new Error(`the test has to provide ${name}`) }

/**
 * 按名字取真正的模块，展开进测试的依赖表。`names` 写成被测文件里的样子，相对路径要说明 `from`。
 * `given` 里的模块直接用，键是包名或者 `@/` 开头的路径
 */
export function loadSourceModules(names, given = {}, from = '@/main') {
  const loaded = new Map()
  const load = name => {
    if (name in given) return given[name]
    if (loaded.has(name)) return loaded.get(name)
    if (!name.startsWith('@/')) return missing(name)
    const exports = {}
    loaded.set(name, exports)
    new Function('require', 'exports', transpile(read(name), ts.ModuleKind.CommonJS))(specifier => load(nameOf(specifier, name)), exports)
    return exports
  }
  return Object.fromEntries(names.map(name => [name, load(nameOf(name, from))]))
}

/** 给用 data: 地址加载源文件的测试：引用全部换成可以直接加载的地址。`urls` 里给的模块用给的地址 */
export function sourceUrls(urls = {}) {
  const known = { ...urls }
  const urlOf = name => (known[name] ??= name.startsWith('@/')
    ? `data:text/javascript;base64,${Buffer.from(inline(read(name), name)).toString('base64')}` : missing(name))
  /** `source` 是 `from` 这个模块的代码 */
  const inline = (source, from) => {
    const compiled = transpile(source, ts.ModuleKind.ES2022)
    const parsed = ts.createSourceFile('source.mjs', compiled, ts.ScriptTarget.ES2022, true, ts.ScriptKind.JS)
    const places = parsed.statements.map(node => node.moduleSpecifier).filter(Boolean).reverse()
    return places.reduce((text, node) => (node.text.startsWith('data:') ? text
      : `${text.slice(0, node.getStart(parsed))}'${urlOf(nameOf(node.text, from))}'${text.slice(node.end)}`), compiled)
  }
  return { inline, urlOf }
}
