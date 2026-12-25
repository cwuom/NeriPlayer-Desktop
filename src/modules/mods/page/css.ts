// 把模组写的颜色和排版变成样式。主题色用应用自己的变量，换主题和深浅色时自己会变
import { FULL_CORNER, type PageColor, type PageEdges, type ViewAlign, type ViewJustify, type ViewSize, type ViewStyle } from './styles'

export type CssStyle = Record<string, string | number>

const FIXED: Record<string, string> = {
  transparent: 'transparent', black: 'rgb(0, 0, 0)', white: 'rgb(255, 255, 255)', background: 'var(--md-surface)', onBackground: 'var(--md-on-surface)',
}
const kebab = (name: string): string => name.replace(/[A-Z]/g, letter => `-${letter.toLowerCase()}`)

/** macOS 10.15 自带的 WebKit 混不了颜色，淡的用中性灰代替，浓的照原样画 */
const canMix = (): boolean => typeof CSS === 'undefined' || !CSS.supports || CSS.supports('color', 'color-mix(in srgb, red 50%, blue)')

function faded(base: string, alpha: number): string {
  if (base === 'transparent' || alpha === 0) return 'transparent'
  if (canMix()) return `color-mix(in srgb, ${base} ${Math.round(alpha * 1000) / 10}%, transparent)`
  return alpha < 0.5 ? `rgba(127, 127, 127, ${Math.round(alpha * 100) / 100})` : base
}

export function colorCss(color: PageColor): string {
  if (color.rgb) return `rgba(${color.rgb.join(', ')}, ${Math.round(color.alpha * 1000) / 1000})`
  const role = color.role ?? 'onSurface'
  const base = FIXED[role] ?? `var(--md-${kebab(role)})`
  return color.alpha === 1 ? base : faded(base, color.alpha)
}

/** 页面的角度 0 是从左到右，样式里的 0 是从下到上 */
export const gradientCss = (colors: readonly PageColor[], angle: number): string =>
  `linear-gradient(${angle + 90}deg, ${colors.map(colorCss).join(', ')})`

/** 盖在上面的字用什么颜色，淡得透出页面底色的不用换 */
export function inkOn(fill: PageColor | null): string | null {
  if (!fill || fill.alpha < 0.5 || fill.role === 'transparent') return null
  if (fill.rgb) return luminance(fill.rgb) > 0.45 ? 'rgb(0, 0, 0)' : 'rgb(255, 255, 255)'
  return INKS[fill.role ?? ''] ?? 'var(--md-on-surface)'
}

const INKS: Record<string, string> = {
  black: 'rgb(255, 255, 255)', white: 'rgb(0, 0, 0)', inverseSurface: 'var(--md-inverse-on-surface)', inversePrimary: 'var(--md-on-primary-container)',
  surfaceVariant: 'var(--md-on-surface-variant)', outline: 'var(--md-surface)',
  ...Object.fromEntries(['primary', 'secondary', 'tertiary', 'error'].flatMap(name => [
    [name, `var(--md-on-${name})`], [`${name}Container`, `var(--md-on-${name}-container)`],
    [`on${name[0].toUpperCase()}${name.slice(1)}`, `var(--md-${name})`],
    [`on${name[0].toUpperCase()}${name.slice(1)}Container`, `var(--md-${name}-container)`],
  ])),
  onSurface: 'var(--md-surface)', onBackground: 'var(--md-surface)', onSurfaceVariant: 'var(--md-surface)', inverseOnSurface: 'var(--md-inverse-surface)',
}

function luminance(rgb: readonly number[]): number {
  const [red, green, blue] = rgb.map(part => {
    const value = part / 255
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4
  })
  return red * 0.2126 + green * 0.7152 + blue * 0.0722
}

/** 换了底色的地方，里面的字和次要的字各用什么颜色 */
export function inkVariables(style: ViewStyle): CssStyle {
  const ink = inkOn(fillOf(style))
  return ink ? { color: ink, '--page-ink': ink, '--page-ink-soft': faded(ink, 0.78) } : {}
}

/** 渐变时按中间的颜色决定 */
export const fillOf = (style: ViewStyle): PageColor | null =>
  style.gradient ? style.gradient.colors[style.gradient.colors.length >> 1] : style.color

const ALIGN: Record<ViewAlign, string> = { start: 'flex-start', center: 'center', end: 'flex-end', stretch: 'stretch' }
const JUSTIFY: Record<ViewJustify, string> = {
  start: 'flex-start', center: 'center', end: 'flex-end', between: 'space-between', around: 'space-around', evenly: 'space-evenly',
}
export const alignCss = (align: ViewAlign): string => ALIGN[align]
export const justifyCss = (justify: ViewJustify): string => JUSTIFY[justify]
/** 叠在一起时用网格排，两端对齐没有意义 */
export const stackJustifyCss = (justify: ViewJustify): string =>
  ({ start: 'start', center: 'center', end: 'end' } as Partial<Record<ViewJustify, string>>)[justify] ?? 'center'

const px = (value: number): string => `${value}px`
const edgesCss = (edges: PageEdges): string => [edges.top, edges.right, edges.bottom, edges.left].map(px).join(' ')
const cornersCss = (corners: readonly number[]): string => corners.map(corner => (corner >= FULL_CORNER ? '9999px' : px(corner))).join(' ')

function sizeCss(size: ViewSize): string {
  return size.px == null ? `${Math.round((size.part ?? 1) * 10_000) / 100}%` : px(size.px)
}

function moved({ rotate, scale, offset: [x, y] }: ViewStyle): string {
  const parts = [x || y ? `translate(${x}px, ${y}px)` : '', rotate ? `rotate(${rotate}deg)` : '', scale === 1 ? '' : `scale(${scale})`]
  return parts.filter(Boolean).join(' ')
}

function sizes(style: ViewStyle): CssStyle {
  return {
    ...(style.width ? { width: sizeCss(style.width) } : {}),
    ...(style.height ? { height: sizeCss(style.height) } : {}),
    ...(style.ratio ? { aspectRatio: String(style.ratio) } : {}),
    ...(style.width?.px != null ? { flexShrink: 0 } : {}),
  }
}

function shadowsOf({ border, shadow }: ViewStyle): string {
  const edge = border?.width ? `inset 0 0 0 ${border.width}px ${colorCss(border.color)}` : ''
  const below = shadow ? `0 ${Math.round(shadow / 3)}px ${Math.round(shadow * 1.6)}px rgba(0, 0, 0, 0.18)` : ''
  return [edge, below].filter(Boolean).join(', ')
}

function painted(style: ViewStyle): CssStyle {
  const { color, gradient, corners } = style
  const boxShadow = shadowsOf(style)
  return {
    ...(color ? { backgroundColor: colorCss(color) } : {}),
    ...(gradient ? { backgroundImage: gradientCss(gradient.colors, gradient.angle) } : {}),
    ...(boxShadow ? { boxShadow } : {}),
    ...(corners.length ? { borderRadius: cornersCss(corners), overflow: 'hidden' } : {}),
  }
}

const hasEdges = ({ top, right, bottom, left }: PageEdges): boolean => top + right + bottom + left > 0

function effects(style: ViewStyle): CssStyle {
  const transform = moved(style)
  return {
    ...(style.blur ? { filter: `blur(${style.blur / 2}px)` } : {}),
    ...(transform ? { transform } : {}),
    ...(style.alpha < 1 ? { opacity: style.alpha } : {}),
  }
}

/** 大小、底色、边框、圆角和内边距。`padded` 为假时内边距由里面自己留 */
export const boxCss = (style: ViewStyle, padded = true): CssStyle => ({
  ...sizes(style),
  ...painted(style),
  ...effects(style),
  ...(padded && hasEdges(style.padding) ? { padding: edgesCss(style.padding) } : {}),
})

export { edgesCss }
