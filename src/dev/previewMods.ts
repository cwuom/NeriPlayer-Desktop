// 浏览器预览里装着的模组：列表、设置、安装和登录都能点，用来看界面。
// 页面的内容在 previewModPages.ts，音源的内容在 previewModSources.ts
import { answerModPage } from './previewModPages'
import { answerModSource } from './previewModSources'

/** 和真的后端一样，模组的回答是 JSON 文字 */
function called(args: Record<string, unknown>): string {
  const [modId, method] = [String(args.modId), String(args.method)]
  const input = JSON.parse(String(args.input ?? 'null')) as Record<string, unknown> | null
  const answer = answerModPage(modId, method, input) ?? answerModSource(modId, method, input) ?? null
  return JSON.stringify(answer)
}

export function respondMods(cmd: string, args: Record<string, unknown> = {}): unknown {
  switch (cmd) {
    case 'mod_connect':
    case 'mod_list': return []
    case 'mod_call':
    case 'mod_tapped': return called(args)
    default: return cmd.startsWith('mod_') ? null : undefined
  }
}
