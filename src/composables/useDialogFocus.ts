import { nextTick, onBeforeUnmount, watch, type Ref } from 'vue'

const FOCUSABLE = 'a[href], button, input, select, textarea, [contenteditable="true"], [tabindex]'

function focusableItems(panel: HTMLElement): HTMLElement[] {
  return [...panel.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(element =>
    element.tabIndex >= 0 && !element.matches(':disabled') && element.getClientRects().length > 0)
}

/**
 * 模态窗口的焦点：打开时移进窗口，Tab 只在窗口里循环，关闭后回到打开它的控件。
 * 内容自己把焦点放到输入框里的不抢；关闭时焦点已经去了别处也不拉回来
 */
export function useDialogFocus(isOpen: () => boolean, panel: Ref<HTMLElement | undefined>) {
  let opener: HTMLElement | null = null

  async function moveInside() {
    const active = document.activeElement
    opener = active instanceof HTMLElement && active !== document.body ? active : null
    await nextTick()
    const element = panel.value
    if (isOpen() && element && !element.contains(document.activeElement)) element.focus({ preventScroll: true })
  }

  function restore() {
    const target = opener
    opener = null
    const active = document.activeElement
    const focusLeftBehind = !active || active === document.body || !!panel.value?.contains(active)
    if (target?.isConnected && focusLeftBehind) target.focus({ preventScroll: true })
  }

  /** 每一步都自己移：macOS 的 WebView 默认跳过按钮，只拦首尾两个控件会从中间漏出窗口 */
  function keepTabInside(event: KeyboardEvent) {
    const element = panel.value
    if (!element || event.defaultPrevented) return
    event.preventDefault()
    const items = focusableItems(element)
    const index = items.findIndex(item => item === document.activeElement)
    const next = event.shiftKey ? (index > 0 ? index : items.length) - 1 : (index + 1) % items.length
    ;(items[next] ?? element).focus()
  }

  // sync：打开它的那一刻焦点还在触发控件上，等渲染完再记就可能已经丢了
  watch(isOpen, open => { if (open) void moveInside(); else restore() }, { flush: 'sync' })
  if (isOpen()) void moveInside()
  onBeforeUnmount(restore)

  return { keepTabInside }
}
