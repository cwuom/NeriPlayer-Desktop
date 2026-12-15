// 屏蔽 WebView 自带的页面缩放：触控板双指捏合在 Chromium/WebView2 里会以 ctrl+wheel 送达，
// WebKit 则是 gesture* 事件。之前用户误触捏合后整页被放大/缩小且不会自动恢复，
// 表现为“界面莫名其妙缩放了”。缩放只允许通过设置里的界面缩放调整。
// 只取消默认行为、不拦截传播：封面预览等界面仍能收到捏合事件自行缩放。
// Windows 主窗口为了让捏合事件送达页面，原生侧没有关掉 WebView2 的缩放（见 startup/main_window.rs），
// 所以 Ctrl +/-/0 也在这里取消；触摸屏捏合由 global.scss 里 html 的 touch-action 关掉。

function isZoomWheel(event: WheelEvent): boolean {
  return event.ctrlKey || event.metaKey
}

/** WebView2 的缩放快捷键按虚拟键码匹配，与键盘布局无关：主键盘与小键盘的 + - 0 */
const ZOOM_KEY_CODES = new Set([187, 189, 48, 107, 109, 96])

function isZoomKey(event: KeyboardEvent): boolean {
  // Ctrl+Alt 是 AltGr，用来输入字符
  return event.ctrlKey && !event.altKey && ZOOM_KEY_CODES.has(event.keyCode)
}

export function installZoomGuard(target: Window = window): () => void {
  const onWheel = (event: WheelEvent) => {
    if (isZoomWheel(event)) event.preventDefault()
  }
  const onGesture = (event: Event) => event.preventDefault()
  const onKeydown = (event: KeyboardEvent) => {
    if (isZoomKey(event)) event.preventDefault()
  }
  // passive: false 才能在滚轮事件里取消默认缩放
  target.addEventListener('wheel', onWheel, { passive: false, capture: true })
  target.addEventListener('keydown', onKeydown, { capture: true })
  for (const type of ['gesturestart', 'gesturechange', 'gestureend']) {
    target.addEventListener(type, onGesture, { passive: false })
  }
  return () => {
    target.removeEventListener('wheel', onWheel, { capture: true })
    target.removeEventListener('keydown', onKeydown, { capture: true })
    for (const type of ['gesturestart', 'gesturechange', 'gestureend']) {
      target.removeEventListener(type, onGesture)
    }
  }
}
