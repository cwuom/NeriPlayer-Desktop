// 回归：专辑/歌单详情页 .detail-hero 默认底对齐（让较矮的信息区贴近列表），
// 若封面未显式顶对齐，点击简介「展开」使信息区高于封面时，封面会被一起拖到下方。
// 窄容器改为纵向居中排布时，封面须恢复居中，避免被顶对齐拉到左侧。
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'

const detail = await readFile(new URL('../src/styles/detail-view.scss', import.meta.url), 'utf8')

function ruleBody(source, headerPattern) {
  const match = headerPattern.exec(source)
  assert.ok(match, `rule missing for ${headerPattern}`)
  let depth = 0
  for (let i = source.indexOf('{', match.index); i < source.length; i++) {
    if (source[i] === '{') depth++
    if (source[i] === '}' && --depth === 0) return source.slice(match.index, i + 1)
  }
  throw new Error(`rule not closed for ${headerPattern}`)
}

const heroCover = ruleBody(detail, /^\.hero-cover \{/m)
assert.match(
  heroCover,
  /^\s*align-self:\s*flex-start;/m,
  '.hero-cover must stay top-aligned so expanding album description does not push it down',
)

const narrowHero = ruleBody(detail, /^@container \(max-width:\s*560px\) \{/m)
assert.match(
  narrowHero,
  /\.hero-cover\s*\{[^}]*align-self:\s*(center|auto);?/,
  'narrow stacked .detail-hero must restore centered alignment on .hero-cover',
)

console.log('detail hero cover alignment: ok')
