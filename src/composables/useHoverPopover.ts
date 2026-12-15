import { onUnmounted, watch, type Ref } from 'vue'

/** 鼠标停在按钮上多久才展开：路过的鼠标不会把弹层带出来 */
export const HOVER_OPEN_DELAY_MS = 250
/** 离开后多久收回：从按钮移到弹层要跨过一段缝隙，短暂离开不算离开 */
export const HOVER_CLOSE_DELAY_MS = 320

export interface HoverPopoverOptions {
  isOpen: () => boolean
  open: () => void
  close: () => void
  /** 其它面板开着时不靠悬停抢占，免得鼠标路过就把用户正在看的面板关掉 */
  canOpen?: () => boolean
  /** 弹层里正在输入数值时，鼠标移开也不收回 */
  isEditing?: () => boolean
  openDelayMs?: number
  closeDelayMs?: number
}

interface HoverPointerEvent {
  pointerType: string
  buttons: number
}

type Timer = ReturnType<typeof setTimeout>

/**
 * 悬停展开的弹层（#107）。只对鼠标生效，触屏和手写笔仍是点按切换。
 * 悬停展开后点按钮把它"钉住"，之后和点开的一样，再点一次或点外面才关；
 * 按住鼠标拖滑条时移出范围不收回，松开后再按离开处理
 */
export function createHoverPopover(options: HoverPopoverOptions) {
  const openDelay = options.openDelayMs ?? HOVER_OPEN_DELAY_MS
  const closeDelay = options.closeDelayMs ?? HOVER_CLOSE_DELAY_MS
  let openTimer: Timer | null = null
  let closeTimer: Timer | null = null
  let hoverOpened = false
  let inside = false
  let held = false

  const clearOpen = () => { if (openTimer) clearTimeout(openTimer); openTimer = null }
  const clearClose = () => { if (closeTimer) clearTimeout(closeTimer); closeTimer = null }

  function scheduleClose() {
    clearClose()
    if (!hoverOpened) return
    closeTimer = setTimeout(() => {
      closeTimer = null
      if (!hoverOpened || inside || held || options.isEditing?.()) return
      hoverOpened = false
      if (options.isOpen()) options.close()
    }, closeDelay)
  }

  return {
    pointerEnter(event: HoverPointerEvent) {
      if (event.pointerType !== 'mouse') return
      inside = true
      clearClose()
      if (options.isOpen() || openTimer) return
      openTimer = setTimeout(() => {
        openTimer = null
        if (!inside || options.isOpen() || options.canOpen?.() === false) return
        hoverOpened = true
        options.open()
      }, openDelay)
    },
    pointerLeave(event: HoverPointerEvent) {
      if (event.pointerType !== 'mouse') return
      inside = false
      clearOpen()
      held = (event.buttons & 1) === 1
      if (!held) scheduleClose()
    },
    /** 任意位置松开鼠标：拖滑条拖到外面松手时，补一次离开 */
    pointerRelease() {
      if (!held) return
      held = false
      if (!inside) scheduleClose()
    },
    /** 按钮点击：悬停展开的弹层被钉住，其它情况交给原来的切换逻辑 */
    click(toggle: () => void) {
      clearOpen()
      clearClose()
      if (hoverOpened && options.isOpen()) {
        hoverOpened = false
        return
      }
      hoverOpened = false
      toggle()
    },
    /** 弹层被别的途径关掉（Esc、点外面、打开别的面板）后不再跟踪悬停状态 */
    closed() {
      hoverOpened = false
      held = false
      clearOpen()
      clearClose()
    },
    dispose() {
      clearOpen()
      clearClose()
    },
  }
}

/** 组件里使用：随组件卸载清理计时器，并监听全局松开鼠标 */
export function useHoverPopover(
  root: Ref<HTMLElement | undefined>,
  options: Omit<HoverPopoverOptions, 'isEditing'>,
) {
  const controller = createHoverPopover({
    ...options,
    isEditing: () => {
      const active = typeof document === 'undefined' ? null : document.activeElement
      return active instanceof HTMLInputElement && active.type !== 'range' && !!root.value?.contains(active)
    },
  })
  const release = () => controller.pointerRelease()
  if (typeof window !== 'undefined') window.addEventListener('pointerup', release, true)
  watch(options.isOpen, open => { if (!open) controller.closed() })
  onUnmounted(() => {
    controller.dispose()
    if (typeof window !== 'undefined') window.removeEventListener('pointerup', release, true)
  })
  return controller
}
