import type { Plugin, UserConfig } from 'vite'

/**
 * macOS 上界面用系统自带的 WebKit，安装包允许的最低系统（tauri.conf.json 的 minimumSystemVersion，10.15）
 * 带的是 Safari 13，而且不随应用更新。脚本语法降级到这一档；缺的接口由
 * src/utils/__tests__/webviewSyntax.test.ts 拦在源码里
 */
export const BUILD_TARGET = ['es2020', 'edge88', 'chrome87', 'safari13']

const LOOKBEHIND = /\(\?<[=!]/

/**
 * 构建目标不会改写正则：Safari 16.4 之前遇到后行断言就抛 SyntaxError，写在模块顶层会让主窗口起不来。
 * 源码有单测看着，这里连同依赖一起查最终产物，混进来就让构建失败
 */
export function rejectLookbehind(): Plugin {
  return {
    name: 'neri-reject-lookbehind',
    apply: 'build',
    generateBundle(_options, bundle) {
      for (const chunk of Object.values(bundle)) {
        if (chunk.type !== 'chunk') continue
        const at = chunk.code.search(LOOKBEHIND)
        if (at < 0) continue
        this.error(`${chunk.fileName}: regular expression lookbehind breaks startup before Safari 16.4 `
          + `near ${JSON.stringify(chunk.code.slice(Math.max(0, at - 40), at + 40))}`)
      }
    },
  }
}

const COLOR_MIX = 'color-mix('

/** 从 `(` 之后找到配对的 `)`，返回它的下标 */
function closingParen(value: string, start: number): number {
  let depth = 1
  for (let index = start; index < value.length; index++) {
    if (value[index] === '(') depth++
    else if (value[index] === ')' && --depth === 0) return index
  }
  return -1
}

function splitArguments(value: string): string[] {
  const parts: string[] = []
  let depth = 0
  let start = 0
  for (let index = 0; index < value.length; index++) {
    if (value[index] === '(') depth++
    else if (value[index] === ')') depth--
    else if (value[index] === ',' && depth === 0) {
      parts.push(value.slice(start, index).trim())
      start = index + 1
    }
  }
  parts.push(value.slice(start).trim())
  return parts
}

/** 混合结果的近似：偏向哪边就取哪边；淡淡的一层底色用中性灰，深浅主题上都看得出来 */
function approximateMix(mix: string): string | null {
  const [, first, second] = splitArguments(mix)
  const weight = /^(.*?)\s+([\d.]+)%$/s.exec(first ?? '')
  if (!weight || !second) return null
  const color = approximateColorMix(weight[1])
  const percent = Number(weight[2])
  if (color === null) return null
  if (second !== 'transparent') return percent >= 50 ? color : approximateColorMix(second)
  if (percent >= 40) return color
  return `rgba(127, 127, 127, ${Math.round(percent * 1.6) / 100})`
}

/** 把值里的每个 color-mix() 换成近似颜色；有认不出的写法时返回 null */
export function approximateColorMix(value: string): string | null {
  let result = ''
  let rest = value
  for (;;) {
    const at = rest.indexOf(COLOR_MIX)
    if (at < 0) return result + rest
    const start = at + COLOR_MIX.length
    const end = closingParen(rest, start)
    const color = end < 0 ? null : approximateMix(rest.slice(start, end))
    if (color === null) return null
    result += rest.slice(0, at) + color
    rest = rest.slice(end + 1)
  }
}

// Vite 的类型声明里就有 postcss，从配置项推出插件类型，不单独引入依赖
type PostcssOptions = Exclude<NonNullable<NonNullable<UserConfig['css']>['postcss']>, string>
export type PostcssPlugin = Extract<NonNullable<PostcssOptions['plugins']>[number], { postcssPlugin: string }>

/**
 * Safari 16.2 之前没有 color-mix()，用到它的底色、描边和文字颜色会整条失效。
 * 带 var() 的声明解析时总会被接受、到计算时才作废，写两条声明垫底没有用，所以在每条规则后面
 * 补一段 `@supports not`；支持 color-mix 的引擎不受影响
 */
export const colorMixFallback: PostcssPlugin = {
  postcssPlugin: 'neri-color-mix-fallback',
  OnceExit(root, { AtRule }) {
    root.walkRules((rule) => {
      // 关键帧里不能再套 @supports；动画少一个颜色不影响使用
      if (rule.parent?.type === 'atrule' && /keyframes$/i.test(rule.parent.name)) return
      const nodes = rule.nodes.flatMap((node) => {
        if (node.type !== 'decl' || !node.value.includes(COLOR_MIX)) return []
        const value = approximateColorMix(node.value)
        return value === null ? [] : [node.clone({ value })]
      })
      if (!nodes.length) return
      const params = 'not (color: color-mix(in srgb, red 50%, blue))'
      // 补出来的规则已经不含 color-mix，遍历到它时不会再补一次
      rule.after(new AtRule({ name: 'supports', params, nodes: [rule.clone({ nodes })] }))
    })
  },
}
