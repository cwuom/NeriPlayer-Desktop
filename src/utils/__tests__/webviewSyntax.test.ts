import { readdirSync, readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { preprocessCSS, resolveConfig } from 'vite'
import { describe, expect, it } from 'vitest'
import { approximateColorMix, BUILD_TARGET, rejectLookbehind } from '../../../tools/vite/oldWebKit'
import { approximateOklch, expandIs } from '../../../tools/vite/oldWebKitCss'

// 直接读磁盘：用 ?raw 导入的话，覆盖率会把源码文本当成模块本身来统计
const root = new URL('../../', import.meta.url)
const appConfig = resolveConfig({ configFile: fileURLToPath(new URL('../vite.config.ts', root)), logLevel: 'silent' }, 'build')
const sources = readdirSync(root, { recursive: true, encoding: 'utf8' })
  .map(path => path.replaceAll('\\', '/'))
  .filter(path => /\.(ts|vue)$/.test(path) && !path.includes('__tests__') && !path.startsWith('dev/'))
  .map(path => ({ path, code: readFileSync(new URL(path, root), 'utf8') }))

function offenders(pattern: RegExp, allowed: string[] = []): string[] {
  return sources.filter(({ path, code }) => pattern.test(code) && !allowed.includes(path)).map(({ path }) => path)
}

// 界面用系统自带的 WebKit，macOS 10.15 只有 Safari 13；构建目标只降级语法，缺的接口要在源码里避开
describe('sources stay within the WebKit of the oldest supported macOS', () => {
  it('reads the whole source tree', () => expect(sources.length).toBeGreaterThan(100))

  // Safari 16.4 / WebKitGTK 2.40 之前遇到后行断言就抛 SyntaxError，写在模块顶层会让主窗口起不来
  it('uses no regular expression lookbehind', () => expect(offenders(/\(\?<[=!]/)).toEqual([]))

  it.each([
    ['crypto.randomUUID (Safari 15.4)', /crypto\??\.randomUUID/, ['utils/compat/uuid.ts']],
    ['BigInt (Safari 14)', /\bBigInt\(|getBig(?:Int|Uint)64|(?:^|[^\w.])\d+n\b/m, []],
    ['replaceChildren (Safari 14)', /\.replaceChildren\(/, []],
    ['MediaQueryList events (Safari 14)', /matchMedia\([^\n]*\)\.(?:add|remove)EventListener/, []],
    ['structuredClone (Safari 15.4)', /\bstructuredClone\(/, []],
    ['Object.hasOwn, at(), findLast() (Safari 15.4)', /Object\.hasOwn\(|\.at\(|\.findLast(?:Index)?\(/, []],
    ['array copies (Safari 16)', /\.to(?:Sorted|Reversed|Spliced)\(/, []],
    ['AbortSignal helpers (Safari 16)', /AbortSignal\.(?:any|timeout)\(|\.throwIfAborted\(/, []],
    ['WeakRef, Promise.any (Safari 14.1)', /new (?:WeakRef|FinalizationRegistry)\b|Promise\.(?:any|withResolvers)\(/, []],
  ] as Array<[string, RegExp, string[]]>)('avoids %s', (_name, pattern, allowed) => {
    expect(offenders(pattern, allowed)).toEqual([])
  })

  it('builds for the system version the installer accepts', async () => {
    const config = JSON.parse(readFileSync(new URL('../src-tauri/tauri.conf.json', root), 'utf8'))
    // 提高或降低最低系统时要一起改：10.15 自带 Safari 13，11 自带 14，12 自带 15
    expect(config.bundle.macOS.minimumSystemVersion).toBe('10.15')
    expect(BUILD_TARGET).toContain('safari13')
    const { build, plugins } = await appConfig
    expect(build.target).toEqual(BUILD_TARGET)
    expect(plugins.map(plugin => plugin.name)).toContain(rejectLookbehind().name)
  })
})

describe('color-mix fallback', () => {
  it('adds an approximation next to each rule for engines without color-mix', async () => {
    const source = '.a { color: red; background: color-mix(in srgb, var(--x) 80%, transparent) } .b { color: blue }'
      + ' @media print { .c { --tint: color-mix(in srgb, var(--x) 10%, var(--y)) } }'
      + ' @keyframes k { 10% { color: color-mix(in srgb, red 50%, blue) } }'
    const { code } = await preprocessCSS(source, 'sample.css', await appConfig)
    const compact = code.replace(/\s+/g, ' ')
    const query = '@supports not (color: color-mix(in srgb, red 50%, blue))'
    expect(compact.split('@supports')).toHaveLength(3)
    expect(compact).toMatch(new RegExp(`transparent\\) ?} ?${query.replace(/[()]/g, '\\$&')} ?{ ?\\.a ?{ ?background: var\\(--x\\) ?} ?}`))
    expect(compact).toMatch(/@media print \{.*@supports[^{]*\{ ?\.c ?\{ ?--tint: var\(--y\) ?\} ?\} ?\}/)
  })

  it.each([
    ['color-mix(in srgb, var(--md-surface) 72%, transparent)', 'var(--md-surface)'],
    ['color-mix(in srgb, var(--md-on-surface) 10%, transparent)', 'rgba(127, 127, 127, 0.16)'],
    ['color-mix(in srgb, var(--a, rgb(1, 2, 3)) 60%, var(--b))', 'var(--a, rgb(1, 2, 3))'],
    ['color-mix(in oklab, var(--a) 10%, #27272c)', '#27272c'],
    ['linear-gradient(90deg, color-mix(in srgb, currentColor 50%, transparent), transparent 40%)',
      'linear-gradient(90deg, currentColor, transparent 40%)'],
    ['0 0 2px color-mix(in srgb, color-mix(in srgb, red 80%, blue) 90%, white)', '0 0 2px red'],
    ['var(--plain)', 'var(--plain)'],
  ])('approximates %s', (value, expected) => expect(approximateColorMix(value)).toBe(expected))

  it('leaves forms it cannot read to the browser', () => {
    expect(approximateColorMix('color-mix(in srgb, red, blue)')).toBeNull()
    expect(approximateColorMix('color-mix(in srgb, red 10%')).toBeNull()
  })
})

// 新写法在旧引擎上会让整条规则失效：补出来的替代写法只在不支持时生效，支持的引擎看到的样式不变
describe('style fallbacks for old WebKit', () => {
  const compiled = async (source: string) =>
    (await preprocessCSS(source, 'sample.css', await appConfig)).code.replace(/\s+/g, ' ').trim()

  it('spells out inset, which WebKit before 14.1 ignores', async () => {
    const css = await compiled('.a { inset: -7px 0 auto } .b { inset: calc(1px + 2px) 4px !important }')
    expect(css).not.toMatch(/[{; ]inset:/)
    expect(css).toMatch(/\.a \{ top: -7px; right: 0; bottom: auto; left: 0 \}/)
    expect(css).toMatch(/top: calc\(1px \+ 2px\) !important; right: 4px !important; bottom: calc\(1px \+ 2px\) !important; left: 4px !important/)
  })

  it('keeps square covers from collapsing without aspect-ratio', async () => {
    const css = await compiled('.cover { aspect-ratio: 16 / 9; position: relative }')
    expect(css).toMatch(/^\.cover \{ aspect-ratio: 16 \/ 9; position: relative \}/)
    expect(css).toMatch(/@supports not \(aspect-ratio: 1\) ?\{.*\.cover::before ?\{[^}]*padding-top: 56\.25%/)
  })

  it('undoes the fallback where the ratio is reset', async () => {
    const css = await compiled('.single .image { aspect-ratio: auto }')
    expect(css).toMatch(/\.single \.image::before ?\{ ?display: none/)
  })

  it('gives container and viewport units a window based size', async () => {
    const css = await compiled('.a { width: clamp(156px, 20cqi, 232px); max-height: calc(100dvh - 16px) }')
    expect(css).toMatch(/@supports not \(width: 1cqi\) ?\{ ?\.a ?\{ ?width: clamp\(156px, 20vw, 232px\) ?\}/)
    expect(css).toMatch(/@supports not \(height: 1dvh\) ?\{ ?\.a ?\{ ?max-height: calc\(100vh - 16px\) ?\}/)
  })

  it('separates hover from selectors that would invalidate it', async () => {
    const css = await compiled('.a:hover, .a:focus-visible, .a:has(b) { color: red }')
    expect(css).toMatch(/^\.a:hover \{ color: red \} ?\.a:focus-visible, ?\.a:has\(b\) \{ color: red \}$/)
  })

  it('expands :is() only when that cannot change the cascade', () => {
    expect(expandIs('#app :is(.a, .b) ~ *')).toEqual(['#app .a ~ *', '#app .b ~ *'])
    expect(expandIs(':is(.a, .b) :is(.c, .d)')).toEqual(['.a .c', '.a .d', '.b .c', '.b .d'])
    expect(expandIs('.x :is(.a, .b > i)')).toEqual(['.x :is(.a, .b > i)'])
    expect(expandIs('.x :is(.a, i)')).toEqual(['.x :is(.a, i)'])
    expect(expandIs('.x:is(button):hover')).toEqual(['.x:is(button):hover'])
  })

  it('approximates oklch with the same hue', () => {
    expect(approximateOklch('oklch(0.42 0.06 280)')).toBe('hsla(calc(280 - 25), 21%, 34%, 1)')
    expect(approximateOklch('linear-gradient(oklch(0.7 0.17 var(--h) / 0.8), transparent)'))
      .toBe('linear-gradient(hsla(calc(var(--h) - 25), 60%, 57%, 0.8), transparent)')
  })
})
