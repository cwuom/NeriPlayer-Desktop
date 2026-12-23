import { colorMixFallback, type PostcssPlugin } from './oldWebKit'

type Hook = Extract<NonNullable<Extract<PostcssPlugin, { OnceExit?: unknown }>['OnceExit']>, (...args: never[]) => unknown>
type Root = Parameters<Hook>[0]
type Rule = Parameters<Parameters<Root['walkRules']>[0]>[0]

function inKeyframes(rule: Rule): boolean {
  return rule.parent?.type === 'atrule' && /keyframes$/i.test(rule.parent.name)
}

/** 先收齐再改：遍历途中插入的规则会被再次遍历到 */
function rulesOf(root: Root): Rule[] {
  const rules: Rule[] = []
  root.walkRules((rule) => { if (!inKeyframes(rule)) rules.push(rule) })
  return rules
}

/** 按空白拆开属性值，括号里的不拆 */
function splitBySpace(value: string): string[] {
  const parts: string[] = []
  let depth = 0
  let current = ''
  for (const char of value.trim()) {
    if (char === '(') depth++
    else if (char === ')') depth--
    if (/\s/.test(char) && depth === 0) {
      if (current) parts.push(current)
      current = ''
    } else current += char
  }
  return current ? [...parts, current] : parts
}

/** Safari 14.1 之前没有 inset。压缩器只拆数值写法，带 auto 的会原样留下，整条失效后元素宽高变成 0 */
const insetLonghands: PostcssPlugin = {
  postcssPlugin: 'neri-inset-longhands',
  OnceExit(root) {
    root.walkDecls('inset', (decl) => {
      const [top, right = top, bottom = top, left = right] = splitBySpace(decl.value)
      const sides = Object.entries({ top, right, bottom, left })
      decl.replaceWith(...sides.map(([prop, value]) => decl.clone({ prop, value })))
    })
  },
}

/** 新近才有的选择器：认不出其中一个，整条规则连同并列的普通选择器都会作废 */
const NEW_SELECTOR = /:(?:has|is|where|focus-visible)\b/

const SIMPLE_IS = /:is\(\s*((?:\.[\w-]+|[a-z][\w-]*)(?:\s*,\s*(?:\.[\w-]+|[a-z][\w-]*))*)\s*\)/

/** `:is(.a, .b)` 拆成并列的选择器；各项优先级不同时拆开会改变层叠结果，保持原样 */
export function expandIs(selector: string): string[] {
  const match = SIMPLE_IS.exec(selector)
  if (!match) return [selector]
  const options = match[1].split(',').map(option => option.trim())
  const classes = options.filter(option => option.startsWith('.')).length
  if (classes !== 0 && classes !== options.length) return [selector]
  const before = selector.slice(0, match.index)
  const after = selector.slice(match.index + match[0].length)
  // `.x:is(button)` 直接拼起来会变成 `.xbutton`
  if (classes === 0 && /[\w\])-]$/.test(before)) return [selector]
  return options.flatMap(option => expandIs(before + option + after))
}

/** Safari 15.4 之前没有 :has()、:focus-visible，14 之前没有 :is()：与它们并列的 :hover 等要单独成一条规则 */
const separateNewSelectors: PostcssPlugin = {
  postcssPlugin: 'neri-separate-new-selectors',
  OnceExit(root) {
    for (const rule of rulesOf(root)) {
      if (!NEW_SELECTOR.test(rule.selector)) continue
      const selectors = rule.selectors.flatMap(expandIs)
      const known = selectors.filter(selector => !NEW_SELECTOR.test(selector))
      const unknown = selectors.filter(selector => NEW_SELECTOR.test(selector))
      if (known.length && unknown.length) rule.after(rule.clone({ selectors: unknown }))
      rule.selectors = known.length ? known : unknown
    }
  },
}

/** `W / H` 换算成高度占宽度的百分比；`auto` 返回 null */
function heightPercent(ratio: string): number | null {
  const [width, height = 1] = ratio.split('/').map(Number)
  return width > 0 && height > 0 ? Math.round((height / width) * 1e4) / 100 : null
}

/**
 * Safari 15 之前没有 aspect-ratio，靠它撑起来的封面高度是 0。补一段用内边距撑高的写法：
 * 支撑块在弹性、网格容器里是第一项，在普通容器里浮动，都不占宽度；图片改为铺满
 */
const aspectRatioFallback: PostcssPlugin = {
  postcssPlugin: 'neri-aspect-ratio-fallback',
  OnceExit(root, { AtRule, Rule }) {
    for (const rule of rulesOf(root)) {
      const ratio = rule.nodes.flatMap(node => node.type === 'decl' && node.prop === 'aspect-ratio' ? [node.value] : []).pop()
      if (!ratio) continue
      const percent = heightPercent(ratio)
      const add = (suffix: string, declarations: Record<string, string>) => new Rule({
        selectors: rule.selectors.map(selector => selector + suffix),
        nodes: Object.entries(declarations).map(([prop, value]) => ({ prop, value })),
      })
      const nodes = percent === null
        ? [add('::before', { display: 'none' }), add(' > img', { position: 'static' })]
        : [
            add('::before', { content: "''", float: 'left', width: '0', 'padding-top': `${percent}%`, 'grid-area': '1 / 1' }),
            add(' > *', { 'grid-area': '1 / 1' }),
            add(' > img', { position: 'absolute', top: '0', left: '0', width: '100%', height: '100%' }),
          ]
      if (percent !== null && !rule.nodes.some(node => node.type === 'decl' && node.prop === 'position')) {
        nodes.unshift(add('', { position: 'relative' }))
      }
      rule.after(new AtRule({ name: 'supports', params: 'not (aspect-ratio: 1)', nodes }))
    }
  },
}

/** 按容器宽度取的尺寸近似成按窗口宽度取，外面都有 clamp() 限着上下界 */
export function approximateUnits(value: string): string {
  return value.replace(/([\d.])(?:cqi|cqw)\b/g, '$1vw').replace(/([\d.])(?:dvh|svh|lvh)\b/g, '$1vh')
}

/** oklch() 近似成 hsl()：同一色相在两种写法里大约差 25 度 */
export function approximateOklch(value: string): string {
  return value.replace(/oklch\(\s*([\d.]+)\s+([\d.]+)\s+(var\([^)]*\)|[\d.]+)(?:\s*\/\s*([\d.]+))?\s*\)/g,
    (_all, light: string, chroma: string, hue: string, alpha = '1') =>
      `hsla(calc(${hue} - 25), ${Math.min(90, Math.round(Number(chroma) * 350))}%, ${Math.round(Number(light) * 82)}%, ${alpha})`)
}

/** 用到新单位、新颜色写法的声明，在 `@supports not` 里补一份近似的，支持它们的引擎不受影响 */
function approximateWithin(name: string, query: string, used: RegExp, approximate: (value: string) => string): PostcssPlugin {
  return {
    postcssPlugin: name,
    OnceExit(root, { AtRule }) {
      for (const rule of rulesOf(root)) {
        const nodes = rule.nodes.flatMap(node => node.type === 'decl' && used.test(node.value) && approximate(node.value) !== node.value
          ? [node.clone({ value: approximate(node.value) })]
          : [])
        if (nodes.length) rule.after(new AtRule({ name: 'supports', params: `not (${query})`, nodes: [rule.clone({ nodes })] }))
      }
    },
  }
}

/** 界面样式在旧版 WebKit 上的替代写法。会新增规则的排在会拆分选择器的前面，补出来的规则也要拆 */
export const oldWebKitCss: PostcssPlugin[] = [
  insetLonghands,
  aspectRatioFallback,
  approximateWithin('neri-container-unit-fallback', 'width: 1cqi', /[\d.](?:cqi|cqw)\b/, approximateUnits),
  approximateWithin('neri-viewport-unit-fallback', 'height: 1dvh', /[\d.](?:dvh|svh|lvh)\b/, approximateUnits),
  approximateWithin('neri-oklch-fallback', 'color: oklch(0.5 0.1 0)', /\boklch\(/, approximateOklch),
  colorMixFallback,
  separateNewSelectors,
]
