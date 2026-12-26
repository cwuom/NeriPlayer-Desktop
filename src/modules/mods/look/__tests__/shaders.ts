import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'

const SHARED = join(process.cwd(), 'vendor/NeriPlayer-Core/mod')
const FOLDERS = ['assets/mod/bundled', 'examples', 'examples/wave-background/looks']

/** 自带模组和文档例子里的每一个着色器，键是文件名加上在里面排第几 */
export function realShaders(): [name: string, shader: string][] {
  return FOLDERS.flatMap(folder => readdirSync(join(SHARED, folder)).flatMap((file): [string, string][] => {
    if (!/\.(?:js|agsl)$/.test(file)) return []
    const text = readFileSync(join(SHARED, folder, file), 'utf8')
    if (file.endsWith('.agsl')) return [[file, text]]
    return [...text.matchAll(/`([^`]*\bhalf4\s+main\s*\([^`]*)`/g)].map((match, index) => [`${file}#${index}`, match[1]])
  }))
}
