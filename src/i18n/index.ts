import { createI18n } from 'vue-i18n'
import zhCN from './zh-CN.json'
import zhTW from './zh-TW.json'
import en from './en.json'
import ja from './ja.json'

// WebKitGTK 的 View Transition 实现不稳定：语言切换会整树重渲染，在 Linux
// 上曾导致 WebKit 主循环内 SEGV 崩溃（GTK 主循环 -> WebKit 回调 -> JSC）。
// Linux 走平滑降级路径（直接切 locale），Windows/macOS 保留过渡动画。
// i18n 层不依赖平台识别，由入口按平台注入；未注入时按不支持处理，宁可少一段动画
let viewTransitionSupported = false

export function setViewTransitionSupported(supported: boolean) {
  viewTransitionSupported = supported
}

export const SUPPORTED_LOCALES = [
  { code: 'zh-CN', label: '简体中文' },
  { code: 'zh-TW', label: '繁體中文' },
  { code: 'en', label: 'English' },
  { code: 'ja', label: '日本語' },
] as const

// 检测系统语言
function detectLocale(): string {
  // 优先读取存储的设置（后续接入 tauri-plugin-store）
  const stored = localStorage.getItem('locale')
  if (stored) return stored

  const nav = navigator.language || 'zh-CN'
  if (nav === 'zh-TW' || nav === 'zh-Hant') return 'zh-TW'
  if (nav.startsWith('zh')) return 'zh-CN'
  if (nav.startsWith('ja')) return 'ja'
  return 'en'
}

const messages = {
  'zh-CN': zhCN,
  'zh-TW': zhTW,
  en,
  ja,
}

const i18n = createI18n({
  legacy: false,
  locale: detectLocale(),
  fallbackLocale: 'zh-CN',
  // 换文字时 vue-i18n 会改这个对象，给它一份自己的
  messages: { ...messages },
})

export default i18n

interface MessageTree { [key: string]: string | MessageTree }

const treeOf = (value: string | MessageTree | undefined): MessageTree | null =>
  (typeof value === 'object' ? value : null)

/** 换掉 `path` 那一条。路过的每一层都复制一份，原来的不动；没有这一条时什么也不做 */
function withText(tree: MessageTree, path: readonly string[], text: string): MessageTree {
  const [name, ...rest] = path
  if (!Object.prototype.hasOwnProperty.call(tree, name)) return tree
  if (!rest.length) return typeof tree[name] === 'string' ? { ...tree, [name]: text } : tree
  const branch = treeOf(tree[name])
  return branch ? { ...tree, [name]: withText(branch, rest, text) } : tree
}

let changedLocale: keyof typeof messages | null = null

/** 模组换上的界面文字，键是完整的名字。每次都从原来的文字算起，给空的就是全部换回来 */
export function overrideTexts(locale: string, texts: Readonly<Record<string, string>>): void {
  if (changedLocale) i18n.global.setLocaleMessage(changedLocale, messages[changedLocale])
  changedLocale = null
  const entries = Object.entries(texts)
  if (!entries.length || !Object.prototype.hasOwnProperty.call(messages, locale)) return
  const known = locale as keyof typeof messages
  const changed = entries.reduce<MessageTree>((tree, [key, text]) => withText(tree, key.split('.'), text), messages[known])
  i18n.global.setLocaleMessage(known, changed as typeof messages[typeof known])
  changedLocale = known
}

export function setLocale(locale: string, persist = true) {
  // 设置、托盘与配置导入可能传入未内置的语言；vue-i18n 会回退到 fallbackLocale，这里只收窄类型不做校验
  i18n.global.locale.value = locale as typeof i18n.global.locale.value
  if (persist) localStorage.setItem('locale', locale)
  document.documentElement.lang = locale
}

/** 带 View Transition 动画的语言切换 */
export async function setLocaleWithTransition(locale: string, x?: number, y?: number, persist = true) {
  if (!document.startViewTransition || !x || !y || !viewTransitionSupported) {
    setLocale(locale, persist)
    return
  }

  const maxRadius = Math.hypot(
    Math.max(x, window.innerWidth - x),
    Math.max(y, window.innerHeight - y),
  )

  const transition = document.startViewTransition(() => {
    setLocale(locale, persist)
  })

  try {
    await transition.ready
    document.documentElement.animate(
      {
        clipPath: [
          `circle(0px at ${x}px ${y}px)`,
          `circle(${maxRadius}px at ${x}px ${y}px)`,
        ],
      },
      {
        duration: 700,
        easing: 'cubic-bezier(0.2, 0, 0, 1)',
        pseudoElement: '::view-transition-new(root)',
      },
    )
  } catch {
    // 中断无影响
  }
}
