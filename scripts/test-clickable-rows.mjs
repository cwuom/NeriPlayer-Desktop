import assert from 'node:assert/strict'
import { readdir, readFile } from 'node:fs/promises'
import { parse } from 'vue/compiler-sfc'

// 点了有用的 div 必须有办法用键盘点到（src/integrations/rowKeys.ts）。例外写明为什么不需要
const MOUSE_ONLY = new Map([
  ['components/AppToast.vue onDismiss(msg.id)', '提示自己会消失'],
  ['components/NowPlaying.vue closeToolbarPopovers()', '点空白处收起弹层，Esc 也行'],
  ['components/NowPlaying.vue openCoverPreview', '封面的右键菜单里有同一项'],
  ['components/mods/page/BlockList.vue press(row)', '标题是同一个动作的按钮'],
  ['components/stats/StatsMoodSpectrum.vue onClick', '图表'],
  ['components/ui/M3Input.vue focus', '点外框聚焦里面的输入框'],
  ['views/LibraryView.vue togglePlaylistSelection(pl.id)', '多选时整行就是同一个动作'],
  ['views/SettingsView.vue runUpdateAction', '行里的按钮是同一个动作'],
])
const ELEMENT = 1
const DIRECTIVE = 7
const NATIVE = new Set(['button', 'a', 'input', 'select', 'textarea'])

const src = new URL('../src/', import.meta.url)
const files = (await readdir(src, { recursive: true }))
  .map(file => file.replaceAll('\\', '/'))
  .filter(file => file.endsWith('.vue') && !/(^|\/)(debug\/|DebugView)/.test(file))

const names = node => node.props.map(prop => (prop.type === DIRECTIVE ? prop.arg?.content : prop.name))
const hasRowKeys = node => names(node).includes('data-press')
const insideHasRowKeys = node => (node.children ?? [])
  .some(child => (child.type === ELEMENT && hasRowKeys(child)) || insideHasRowKeys(child))

const unreachable = []
const incomplete = []
let rows = 0
function visit(node, file) {
  for (const child of node.children ?? []) visit(child, file)
  if (node.type !== ELEMENT) return
  const attributes = names(node)
  if (hasRowKeys(node)) {
    rows++
    if (!attributes.includes('role') || !attributes.includes('tabindex')) incomplete.push(`${file}:${node.loc.start.line}`)
    return
  }
  // tagType 0 是普通元素，组件自己负责键盘操作
  if (node.tagType !== 0 || NATIVE.has(node.tag)) return
  if (attributes.includes('tabindex') && attributes.includes('keydown')) return
  const click = node.props.find(prop => prop.type === DIRECTIVE && prop.name === 'on' && prop.arg?.content === 'click')
  if (!click?.exp || click.modifiers.some(modifier => modifier.content === 'self')) return
  // 遮罩只管点外面关闭，Esc 有同样的作用
  if (/overlay/.test(node.props.find(prop => prop.name === 'class')?.value?.content ?? '')) return
  if (insideHasRowKeys(node) || MOUSE_ONLY.has(`${file} ${click.exp.loc.source.trim()}`)) return
  unreachable.push(`${file}:${node.loc.start.line} ${click.exp.loc.source.trim()}`)
}
for (const file of files) {
  const template = parse(await readFile(new URL(file, src), 'utf8'), { filename: file }).descriptor.template
  if (template?.ast) visit(template.ast, file)
}

assert.deepEqual(unreachable, [], 'rows that only answer the mouse')
assert.deepEqual(incomplete, [], 'data-press needs role and tabindex next to it')
assert.ok(rows > 0)
console.log(`clickable rows tests passed (${rows} rows)`)
