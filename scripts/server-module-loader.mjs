// 封面、播放、歌词这些通用模块会引用音乐服务器的几个小模块，测试按源文件加载它们，不另写一份假的
import { readFileSync } from 'node:fs'
import ts from 'typescript'

const SERVER_MODULE_FILES = {
  '@/modules/server/serverSong': '../src/modules/server/serverSong.ts',
  '@/modules/server/errors': '../src/modules/server/errors.ts',
  '@/modules/server/audioSource': '../src/modules/server/audioSource.ts',
  './cover/serverCover': '../src/utils/cover/serverCover.ts',
}
const NO_TAURI = {
  invoke: async command => { throw new Error(`unexpected music server request: ${command}`) },
  convertFileSrc: (path, scheme) => `${scheme}://localhost/${encodeURIComponent(path)}`,
}

const transpile = (source, module) => ts.transpileModule(source, {
  compilerOptions: { module, target: ts.ScriptTarget.ES2022 },
}).outputText
const read = file => readFileSync(new URL(file, import.meta.url), 'utf8')
const dataUrl = code => `data:text/javascript;base64,${Buffer.from(code).toString('base64')}`

/** 按导入名取模块，展开进测试的依赖表 */
export function loadServerModules(tauri = {}) {
  return Object.fromEntries(Object.entries(SERVER_MODULE_FILES).map(([name, file]) => {
    const exports = {}
    new Function('require', 'exports', transpile(read(file), ts.ModuleKind.CommonJS))(() => ({ ...NO_TAURI, ...tauri }), exports)
    return [name, exports]
  }))
}

const NO_TAURI_URL = dataUrl(`
  export const invoke = ${NO_TAURI.invoke}
  export const convertFileSrc = ${NO_TAURI.convertFileSrc}
`)

/** 给用 data: 地址加载源文件的测试：把这些导入换成可以直接加载的地址 */
export function inlineServerImports(source, tauriUrl = NO_TAURI_URL) {
  return Object.entries(SERVER_MODULE_FILES).reduce((text, [name, file]) => text.replace(
    `from '${name}'`,
    () => `from '${dataUrl(transpile(read(file).replace("from '@tauri-apps/api/core'", `from '${tauriUrl}'`), ts.ModuleKind.ES2022))}'`,
  ), source)
}
