/** 系统语言对应到界面语言；港澳台和写明繁体的都用繁体，写明简体的（zh-Hans-HK）不算 */
export function localeOfSystem(language: string): 'zh-CN' | 'zh-TW' | 'en' | 'ja' {
  if (/^zh-(?:TW|HK|MO|Hant)\b/i.test(language)) return 'zh-TW'
  if (language.startsWith('zh')) return 'zh-CN'
  return language.startsWith('ja') ? 'ja' : 'en'
}
