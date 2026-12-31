import assert from 'node:assert/strict'
import { readdir, readFile } from 'node:fs/promises'
import { parse } from 'vue/compiler-sfc'

// 图标字体靠文字连字显示，只有图标的按钮不另外起名，屏幕阅读器会念成 arrow_back 之类的代码
const ELEMENT = 1
const TEXT = 2
const INTERPOLATION = 5
const DIRECTIVE = 7
const ICON = /material-symbols-rounded/
// 断开 WebDAV 的按钮和确认框一起改，名字在那边补
const PENDING = new Set(['sync-disconnect-btn'])

const src = new URL('../src/', import.meta.url)
const files = (await readdir(src, { recursive: true }))
  .map(file => file.replaceAll('\\', '/'))
  .filter(file => file.endsWith('.vue') && !/(^|\/)(debug\/|DebugView)/.test(file))

const staticClass = node => node.props.find(prop => prop.name === 'class')?.value?.content ?? ''
const has = (node, name) => node.props.some(prop => (prop.type === DIRECTIVE ? prop.arg?.content : prop.name) === name)

let icons = 0
/** 按钮里图标以外还有没有会被念出来的内容；分不清的（组件、插槽）当作有 */
function speaks(node) {
  if (node.type === TEXT) return node.content.trim() !== ''
  if (node.type === INTERPOLATION) return true
  if (node.type !== ELEMENT) return false
  if (ICON.test(staticClass(node))) { icons++; return false }
  if (node.tagType !== 0 && node.tag !== 'template') return true
  return has(node, 'aria-label') || node.children.some(speaks)
}

const unnamed = []
let buttons = 0
function visit(node, file) {
  for (const child of node.children ?? []) visit(child, file)
  if (node.type !== ELEMENT || node.tag !== 'button') return
  buttons++
  const before = icons
  const silent = !node.children.some(speaks) && icons > before
  if (silent && !PENDING.has(staticClass(node)) && !has(node, 'aria-label') && !has(node, 'title')) unnamed.push(`${file}:${node.loc.start.line} ${staticClass(node)}`)
}
for (const file of files) {
  const template = parse(await readFile(new URL(file, src), 'utf8'), { filename: file }).descriptor.template
  if (template?.ast) visit(template.ast, file)
}

assert.deepEqual(unnamed, [], 'icon-only buttons need a name')
assert.ok(buttons > 0)
console.log(`icon button names tests passed (${buttons} buttons)`)
