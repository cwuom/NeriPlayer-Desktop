/**
 * 这次按键是不是输入法在用（选词、上屏、取消候选）。
 * macOS 的 WebKit 先结束拼字再发 keydown，那时 isComposing 已经是 false，只能靠 keyCode 229 认出来
 */
export function isImeKey(event: KeyboardEvent): boolean {
  return event.isComposing || event.keyCode === 229
}
