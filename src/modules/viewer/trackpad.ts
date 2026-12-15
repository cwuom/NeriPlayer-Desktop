// 把 wheel 事件解读成看图操作：触控板双指滑动平移、捏合缩放，鼠标滚轮缩放。
// Chromium / WebView2 把触控板捏合转成带 ctrlKey 的 wheel 送达，WebKit 走 gesture* 事件，不经过这里
import { pinchWheelFactor, wheelZoomFactor } from './zoom'

export type WheelIntent =
  /** continuous：捏合这类逐帧的连续输入，画面应直接跟手，不再叠加过渡 */
  | { kind: 'zoom'; factor: number; continuous: boolean }
  | { kind: 'pan'; dx: number; dy: number }

export interface WheelInput {
  deltaX: number
  deltaY: number
  deltaMode: number
  ctrlKey: boolean
  metaKey: boolean
  shiftKey: boolean
  timeStamp: number
  /** 非标准字段，三端 WebView 都有；它与 deltaY 的比例能看出设备 */
  wheelDeltaY?: number
}

type WheelDevice = 'mouse' | 'trackpad'

/** 两次事件间隔超过它就当作新的一次滚动，重新判断设备 */
const SEQUENCE_GAP_MS = 250
const NOTCH_WHEEL_DELTA = 120
/** WebKit（macOS / Linux）无论什么设备，wheelDeltaY 都是 deltaY 的 3 倍 */
const WEBKIT_LEGACY_RATIO = 3
/** macOS 普通鼠标每格的最小位移，滚得快时是它的整数倍；触控板给出的是整数或半像素 */
const MAC_MOUSE_STEP = 4.000244140625
/** 比任何鼠标滚轮的一格都小 */
const FINE_DELTA = 4

function isMultipleOf(value: number, step: number): boolean {
  const ratio = value / step
  return ratio >= 1 && Math.abs(ratio - Math.round(ratio)) < 1e-6
}

/** 按 deltaY 与 wheelDeltaY 的比例判断；distance 与 legacy 分别是两者的绝对值 */
function detectByRatio(distance: number, legacy: number): WheelDevice | null {
  // WebView2：触控板的两个值相等，只差向零取整的零头；鼠标一格是 120 对 100，行数设置只改变后者。
  // 界面缩放会让两个值一起变小，所以只能比较比例，不能看是不是 120 的整数倍
  if (legacy > 0 && Math.abs(legacy - distance * WEBKIT_LEGACY_RATIO) >= 1) {
    const truncated = distance - legacy
    return truncated > -0.01 && truncated < 1 ? 'trackpad' : 'mouse'
  }
  // WebKit：比例固定，只能看是不是整格
  return isMultipleOf(legacy, NOTCH_WHEEL_DELTA) || isMultipleOf(distance, MAC_MOUSE_STEP) ? 'mouse' : null
}

/** 单个事件能否说明来自哪种设备；看不出来时返回 null */
function detectDevice(event: WheelInput): WheelDevice | null {
  // 按行 / 按页滚动只有鼠标滚轮会用
  if (event.deltaMode !== 0) return 'mouse'
  // 按住 Shift 时普通滚轮也会变成横向
  if (event.deltaX !== 0 && !event.shiftKey) return 'trackpad'
  const distance = Math.abs(event.deltaY)
  if (distance === 0) return null
  if (distance < FINE_DELTA) return 'trackpad'
  return detectByRatio(distance, Math.abs(event.wheelDeltaY ?? 0))
}

/** 结合同一次滚动里已有的判断 */
function resolveDevice(known: WheelDevice | null, event: WheelInput): WheelDevice | null {
  const detected = detectDevice(event)
  // 触控板快速滑动时位移可能恰好等于整格滚轮，已认定触控板就不改判
  if (detected === 'mouse') return known ?? 'mouse'
  if (detected === 'trackpad') return 'trackpad'
  // 既不像整格滚轮又没有历史可参考，是触控板起手就滑得快；没有竖直位移时不下结论
  return known ?? (event.deltaY !== 0 ? 'trackpad' : null)
}

/** 每次打开查看器建一个；判断结果在同一次滚动内保持，避免惯性滚动中途从平移变成缩放 */
export function createWheelInterpreter(): (event: WheelInput) => WheelIntent {
  let device: WheelDevice | null = null
  let lastTime = Number.NEGATIVE_INFINITY

  return event => {
    if (event.ctrlKey || event.metaKey) {
      return { kind: 'zoom', factor: pinchWheelFactor(event.deltaY), continuous: true }
    }
    device = resolveDevice(event.timeStamp - lastTime > SEQUENCE_GAP_MS ? null : device, event)
    lastTime = event.timeStamp

    if (device === 'mouse' && event.deltaY !== 0) {
      return { kind: 'zoom', factor: wheelZoomFactor(event.deltaY), continuous: false }
    }
    return { kind: 'pan', dx: event.deltaX, dy: event.deltaY }
  }
}
