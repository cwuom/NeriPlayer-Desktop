const TRADITIONAL_TAGS = ['zh-Hant', 'zh-TW', 'zh-HK']
const TRADITIONAL = /^zh-(?:.*-)?(?:Hant|TW|HK|MO)(?:-|$)/i

/**
 * 模组写给界面语言 `tag` 的文字按这个顺序找，越靠前越优先：完整标签、繁体中文的其他写法、主语言，
 * 都没有时中文以外的语言用英文
 */
export function modLanguages(tag: string): string[] {
  if (!tag) return []
  const main = tag.split('-')[0]
  const names = [tag, ...(TRADITIONAL.test(tag) ? TRADITIONAL_TAGS : []), main]
  if (main !== 'zh') names.push('en')
  return [...new Set(names)]
}
