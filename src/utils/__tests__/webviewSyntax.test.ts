import { readdirSync, readFileSync } from 'node:fs'
import { expect, it } from 'vitest'

// 直接读磁盘：用 ?raw 导入的话，覆盖率会把源码文本当成模块本身来统计
const root = new URL('../../', import.meta.url)
const sources = readdirSync(root, { recursive: true, encoding: 'utf8' })
  .filter(path => /\.(ts|vue)$/.test(path) && !path.includes('__tests__'))

// 构建目标不会改写正则：Safari 16.4 / WebKitGTK 2.40 之前遇到后行断言就抛 SyntaxError，写在模块顶层会让主窗口起不来
it('uses no regular expression lookbehind', () => {
  expect(sources.length).toBeGreaterThan(100)
  const offenders = sources.filter(path =>
    /\(\?<[=!]/.test(readFileSync(new URL(path.replaceAll('\\', '/'), root), 'utf8')))
  expect(offenders).toEqual([])
})
