/** 音量按钮上滚轮一格调 5% */
export const VOLUME_WHEEL_STEP = 0.05

let volumeBeforeMute = 0.5

/** 点音量图标或按静音快捷键：有声时静音，静音时回到静音前的音量；两处共用一份，交替用也不会记错 */
export function muteToggledVolume(current: number): number {
  if (current <= 0) return volumeBeforeMute
  volumeBeforeMute = current
  return 0
}

/** 向上滚加大、向下滚减小；结果落在 0~1，按百分比取整避免累积出 0.30000000000000004 */
export function wheelAdjustedVolume(current: number, deltaY: number): number {
  if (!deltaY) return current
  const next = current + (deltaY < 0 ? VOLUME_WHEEL_STEP : -VOLUME_WHEEL_STEP)
  return Math.round(Math.max(0, Math.min(1, next)) * 100) / 100
}

/**
 * 绑在音量滑块的 pointerdown 上：松开后交还焦点。
 * 焦点留在滑块上时，方向键会继续调音量而不是快进，音量条收起后更看不出原因；键盘移过来的焦点不受影响
 */
export function blurAfterDrag(event: PointerEvent) {
  const slider = event.currentTarget
  if (!(slider instanceof HTMLElement)) return
  const release = () => {
    window.removeEventListener('pointerup', release, true)
    window.removeEventListener('pointercancel', release, true)
    slider.blur()
  }
  window.addEventListener('pointerup', release, true)
  window.addEventListener('pointercancel', release, true)
}
