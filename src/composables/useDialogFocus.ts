import { nextTick, onBeforeUnmount, watch, type Ref } from 'vue'

type Panel = Readonly<Ref<HTMLElement | null | undefined>>

const TOAST_ACTION = '.toast-action'
const FOCUSABLE = 'a[href], button, input, select, textarea, [contenteditable="true"], [tabindex]'

function focusableItems(panel: HTMLElement): HTMLElement[] {
  return [...panel.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(element =>
    element.tabIndex >= 0 && !element.matches(':disabled') && element.getClientRects().length > 0)
}

/** 每一步都自己移：macOS 的 WebView 默认跳过按钮，只拦首尾两个控件会从中间漏出窗口 */
function moveTab(element: HTMLElement, event: KeyboardEvent) {
  event.preventDefault()
  // 底部提示里的“撤销”几秒就没了，也要能用 Tab 到
  const items = [...focusableItems(element), ...document.querySelectorAll<HTMLElement>(TOAST_ACTION)]
  const index = items.findIndex(item => item === document.activeElement)
  const next = event.shiftKey ? (index > 0 ? index : items.length) - 1 : (index + 1) % items.length
  ;(items[next] ?? element).focus()
}

// 按打开的先后排，最后打开的在最上面
const openPanels: Panel[] = []

/** 焦点所在的控件被移除（切换子页面、从队列里删歌）后焦点掉回 body，或者停在底部提示上，窗口收不到这次 Tab，要在这里接住 */
function catchLostTab(event: KeyboardEvent) {
  const active = document.activeElement
  if (event.key !== 'Tab' || event.defaultPrevented || (active !== document.body && !active?.matches(TOAST_ACTION))) return
  const element = openPanels[openPanels.length - 1]?.value
  if (element?.getClientRects().length) moveTab(element, event)
}

/**
 * 模态窗口的焦点：打开时移进窗口，Tab 只在窗口里循环，关闭后回到打开它的控件。
 * 内容自己把焦点放到输入框里的不抢；关闭时焦点已经去了别处也不拉回来
 */
export function useDialogFocus(isOpen: () => boolean, panel: Panel) {
  let opener: HTMLElement | null = null

  async function moveInside() {
    if (!openPanels.length) document.addEventListener('keydown', catchLostTab)
    openPanels.push(panel)
    const active = document.activeElement
    opener = active instanceof HTMLElement && active !== document.body ? active : null
    // 这里可能比渲染先收到开关变化，第一次只等到渲染排进队列，第二次才等到它画完
    await nextTick()
    await nextTick()
    const element = panel.value
    if (isOpen() && element && !element.contains(document.activeElement)) element.focus({ preventScroll: true })
  }

  function restore() {
    const index = openPanels.indexOf(panel)
    if (index < 0) return
    openPanels.splice(index, 1)
    if (!openPanels.length) document.removeEventListener('keydown', catchLostTab)
    const target = opener
    opener = null
    const active = document.activeElement
    // 停在底部提示上时也要接走，提示过几秒就没了
    const focusLeftBehind = !active || active === document.body || !!panel.value?.contains(active) || active.matches(TOAST_ACTION)
    // 打开它的控件已经不在了（例如提示里的按钮），就回到下面还开着的窗口
    const next = target?.isConnected ? target : openPanels[openPanels.length - 1]?.value
    if (focusLeftBehind) next?.focus({ preventScroll: true })
  }

  function keepTabInside(event: KeyboardEvent) {
    if (panel.value && !event.defaultPrevented) moveTab(panel.value, event)
  }

  // sync：打开它的那一刻焦点还在触发控件上，等渲染完再记就可能已经丢了
  watch(isOpen, open => { if (open) void moveInside(); else restore() }, { flush: 'sync' })
  if (isOpen()) void moveInside()
  onBeforeUnmount(restore)

  return { keepTabInside }
}
