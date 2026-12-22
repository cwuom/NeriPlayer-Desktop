// 列表和货架的方向键操作：整组只占一个 Tab 停靠点，方向键在项目之间移动焦点。
// 项目用 data-rove 标记，回车、右键菜单键等由项目自己处理。
// 方向键同时是全局快捷键（音量、快进），焦点在列表里时由这里拦下

export interface RovingAxis {
  /** 主轴方向：vertical 用上下键，horizontal 用左右键 */
  axis: 'vertical' | 'horizontal'
  /** 交叉轴一步跨过的项目数（多列列表是每列行数）；为 0 时交叉轴的方向键不处理 */
  stride?: number
}

const STEPS: Record<RovingAxis['axis'], { previous: string; next: string; crossPrevious: string; crossNext: string }> = {
  vertical: { previous: 'ArrowUp', next: 'ArrowDown', crossPrevious: 'ArrowLeft', crossNext: 'ArrowRight' },
  horizontal: { previous: 'ArrowLeft', next: 'ArrowRight', crossPrevious: 'ArrowUp', crossNext: 'ArrowDown' },
}

/** 按键后应该聚焦的位置；不归方向键管的按键返回 null，到头时停在原处 */
export function nextRovingIndex(key: string, index: number, count: number, { axis, stride = 0 }: RovingAxis): number | null {
  if (count <= 0 || index < 0) return null
  const keys = STEPS[axis]
  if (key === 'Home') return 0
  if (key === 'End') return count - 1
  if (key === keys.previous) return Math.max(0, index - 1)
  if (key === keys.next) return Math.min(count - 1, index + 1)
  if (stride > 0 && key === keys.crossPrevious) return index - stride >= 0 ? index - stride : index
  if (stride > 0 && key === keys.crossNext) return index + stride < count ? index + stride : index
  return null
}

function rovingItems(root: Element): HTMLElement[] {
  return [...root.querySelectorAll<HTMLElement>('[data-rove]')]
}

/** 挂在容器的 focusin 上：焦点落到哪一项，Tab 停靠点就跟到哪一项 */
export function syncRovingTabStop(event: FocusEvent): void {
  const root = event.currentTarget as Element
  const current = (event.target as Element).closest<HTMLElement>('[data-rove]')
  if (!current) return
  for (const item of rovingItems(root)) item.tabIndex = item === current ? 0 : -1
}

/** 项目增减之后调用：停靠点那一项可能已经没了，也可能新来了一个，始终只留一个 */
export function ensureRovingTabStop(root: Element | null): void {
  const items = root ? rovingItems(root) : []
  const stop = items.find(item => item.contains(document.activeElement)) ?? items.find(item => item.tabIndex === 0) ?? items[0]
  for (const item of items) item.tabIndex = item === stop ? 0 : -1
}

/** 挂在容器的 keydown 上 */
export function moveRovingFocus(event: KeyboardEvent, options: RovingAxis): void {
  if (event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return
  const root = event.currentTarget as Element
  const items = rovingItems(root)
  const index = items.findIndex(item => item === event.target)
  const next = nextRovingIndex(event.key, index, items.length, options)
  if (next === null) return
  event.preventDefault()
  event.stopPropagation()
  items[next].focus()
}
