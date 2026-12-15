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
/** WebKit 里比任何鼠标滚轮的一格都小 */
const FINE_DELTA = 4
/** 真滚轮的 wheelDeltaY 与 deltaY 之比的上限：系统设为一格 1 行时是 3.6，其余设置更小 */
const MAX_WHEEL_RATIO = 3.7
/** 浮点误差余量 */
const ROUNDING = 0.01

function isMultipleOf(value: number, step: number): boolean {
  const ratio = value / step
  return ratio >= 1 && Math.abs(ratio - Math.round(ratio)) < 1e-6
}

/** certain：单凭这个事件就能下结论，可以推翻同一次滚动里之前的判断 */
interface Evidence {
  device: WheelDevice
  certain: boolean
}

/**
 * WebView2：触控板的两个值相等，wheelDeltaY 只会因取整少 0 到 1；鼠标一格是 120 对 100，行数设置只改变后者。
 * 界面缩放会让两个值一起变小，所以只能比较比例，不能看是不是 120 的整数倍
 */
function evidenceFromWebView2(distance: number, legacy: number): Evidence {
  const truncated = distance - legacy
  const equal = truncated > -ROUNDING && truncated < 1 + ROUNDING
  // 高精度滚轮的位移很小时，取整会把比例抹平，“像触控板”不算定论；触控板则绝不会得出鼠标的比例
  return equal ? { device: 'trackpad', certain: false } : { device: 'mouse', certain: true }
}

/** WebKit：两种设备的比例相同，只能看位移大小 */
function evidenceFromWebKit(distance: number, legacy: number): Evidence {
  if (distance < FINE_DELTA) return { device: 'trackpad', certain: true }
  // 触控板快速滑动时位移可能恰好等于整格，不算定论；不是整格则多半是触控板起手就滑得快
  const notched = isMultipleOf(legacy, NOTCH_WHEEL_DELTA) || isMultipleOf(distance, MAC_MOUSE_STEP)
  return { device: notched ? 'mouse' : 'trackpad', certain: false }
}

/** 单个事件指向哪种设备；没有竖直位移时看不出来，返回 null */
function detectDevice(event: WheelInput): Evidence | null {
  // 按行 / 按页滚动只有鼠标滚轮会用
  if (event.deltaMode !== 0) return { device: 'mouse', certain: true }
  // 按住 Shift 时普通滚轮也会变成横向
  if (event.deltaX !== 0 && !event.shiftKey) return { device: 'trackpad', certain: true }
  const distance = Math.abs(event.deltaY)
  if (distance === 0) return null
  const legacy = Math.abs(event.wheelDeltaY ?? distance * WEBKIT_LEGACY_RATIO)
  // 取整最多让 wheelDeltaY 少 1
  return Math.abs(legacy - distance * WEBKIT_LEGACY_RATIO) < 2
    ? evidenceFromWebKit(distance, legacy)
    : evidenceFromWebView2(distance, legacy)
}

function hasZoomModifier(event: WheelInput): boolean {
  return event.ctrlKey || event.metaKey
}

/**
 * 带 Ctrl / ⌘ 的 wheel 像不像捏合合成的。合成事件的 deltaY 很小，wheelDeltaY 却固定是一整格；
 * 按住按键滚真滚轮或双指滑动时，两个值成比例
 */
function looksLikePinch(event: WheelInput): boolean {
  if (event.wheelDeltaY === undefined) return true
  return Math.abs(event.wheelDeltaY) > Math.abs(event.deltaY) * MAX_WHEEL_RATIO
}

/** 结合同一次滚动里已有的判断 */
function resolveDevice(known: WheelDevice | null, event: WheelInput): WheelDevice | null {
  const evidence = detectDevice(event)
  if (!evidence) return known
  return evidence.certain ? evidence.device : known ?? evidence.device
}

/** 已知设备与按键时这一下滚动的含义 */
function scrollIntent(event: WheelInput, device: WheelDevice | null): WheelIntent {
  const zoom: WheelIntent = { kind: 'zoom', factor: wheelZoomFactor(event.deltaY), continuous: device !== 'mouse' }
  if (hasZoomModifier(event)) return zoom
  // macOS 自己把 Shift+滚轮换成横向，其他平台送到页面的仍是 deltaY
  if (event.shiftKey) return { kind: 'pan', dx: event.deltaX || event.deltaY, dy: 0 }
  if (device === 'mouse' && event.deltaY !== 0) return zoom
  return { kind: 'pan', dx: event.deltaX, dy: event.deltaY }
}

/** 每次打开查看器建一个；判断结果在同一次滚动内保持，避免惯性滚动中途从平移变成缩放 */
export function createWheelInterpreter(): (event: WheelInput) => WheelIntent {
  let device: WheelDevice | null = null
  let pinching = false
  let lastTime = Number.NEGATIVE_INFINITY

  return event => {
    if (event.timeStamp - lastTime > SEQUENCE_GAP_MS) {
      device = null
      pinching = false
    }
    lastTime = event.timeStamp
    // 快速捏合时浏览器会合并更新，单次 deltaY 可能大到像真滚轮，所以认出捏合后整段都按捏合处理
    pinching = hasZoomModifier(event) && (pinching || looksLikePinch(event))
    if (pinching) {
      device = 'trackpad'
      return { kind: 'zoom', factor: pinchWheelFactor(event.deltaY), continuous: true }
    }
    device = resolveDevice(device, event)
    return scrollIntent(event, device)
  }
}
