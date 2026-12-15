import { describe, expect, it } from 'vitest'
import { createWheelInterpreter, type WheelInput } from '@/modules/viewer/trackpad'

let clock = 0

function wheel(init: Partial<WheelInput>, gap = 8): WheelInput {
  clock += gap
  return { deltaX: 0, deltaY: 0, deltaMode: 0, ctrlKey: false, metaKey: false, shiftKey: false, timeStamp: clock, ...init }
}

function kinds(events: WheelInput[]) {
  const interpret = createWheelInterpreter()
  return events.map(event => interpret(event).kind)
}

describe('createWheelInterpreter', () => {
  it('zooms with a notched mouse wheel on every platform', () => {
    // Windows：默认一格 3 行，以及系统设为一次 1 行、一次一屏
    expect(kinds([wheel({ deltaY: 100, wheelDeltaY: -120 })])).toEqual(['zoom'])
    expect(kinds([wheel({ deltaY: -33.33333206176758, wheelDeltaY: 120 })])).toEqual(['zoom'])
    expect(kinds([wheel({ deltaY: 1, deltaMode: 2, wheelDeltaY: -120 })])).toEqual(['zoom'])
    // Linux：一格 40px
    expect(kinds([wheel({ deltaY: 40, wheelDeltaY: -120 })])).toEqual(['zoom'])
    // macOS：慢滚一格与快滚的整数倍
    expect(kinds([wheel({ deltaY: 4.000244140625, wheelDeltaY: -12 })])).toEqual(['zoom'])
    expect(kinds([wheel({ deltaY: 4.000244140625 * 7, wheelDeltaY: -84 })])).toEqual(['zoom'])
  })

  it.each([0.8, 1.1, 1.25, 1.5, 2])('tells the devices apart in WebView2 at %s× interface scale', scale => {
    // WebView2 把两个值都除以界面缩放，wheelDeltaY 再截断取整
    const at = (deltaY: number, legacy: number) => wheel({ deltaY: deltaY / scale, wheelDeltaY: Math.trunc(-legacy / scale) })
    expect(kinds([at(100, 120)])).toEqual(['zoom'])
    // 高精度滚轮一次只走八分之一格
    expect(kinds([at(12.5, 15)])).toEqual(['zoom'])
    // 精确式触控板：竖直滑动没有横向分量，起手就快也能认出
    expect(kinds([at(11, 11), at(120, 120), at(57, 57)])).toEqual(['pan', 'pan', 'pan'])
  })

  it('keeps zooming when a high-resolution wheel reports a tiny step', () => {
    // 评审给出的序列：中间一格取整后两个值几乎相等，看起来像触控板
    expect(kinds([
      wheel({ deltaY: 6.25, wheelDeltaY: -7 }),
      wheel({ deltaY: 3.125, wheelDeltaY: -3 }),
      wheel({ deltaY: 6.25, wheelDeltaY: -7 }),
    ])).toEqual(['zoom', 'zoom', 'zoom'])
    // 从小位移开始时第一格无从分辨，之后的鼠标比例能纠正过来
    expect(kinds([
      wheel({ deltaY: 3.125, wheelDeltaY: -3 }),
      wheel({ deltaY: 6.25, wheelDeltaY: -7 }),
      wheel({ deltaY: 3.125, wheelDeltaY: -3 }),
    ])).toEqual(['pan', 'zoom', 'zoom'])
  })

  it('tolerates how each engine rounds wheelDeltaY for a trackpad', () => {
    // WebView2：浮点误差让截断后恰好少 1
    expect(kinds([wheel({ deltaY: 70, wheelDeltaY: -69 })])).toEqual(['pan'])
    expect(kinds([wheel({ deltaY: 315, wheelDeltaY: -314 })])).toEqual(['pan'])
    // macOS WKWebView 实测：21 对 62，而不是 63
    expect(kinds([wheel({ deltaY: 21, wheelDeltaY: -62 })])).toEqual(['pan'])
    // 慢速滑动的一次位移，界面缩放后 wheelDeltaY 会截断成 0
    expect(kinds([wheel({ deltaY: 0.8, wheelDeltaY: 0 })])).toEqual(['pan'])
  })

  it('lets sideways finger movement overrule an earlier mouse guess', () => {
    // macOS 触控板第一下恰好 40px，与整格滚轮一样
    expect(kinds([
      wheel({ deltaY: 40, wheelDeltaY: -120 }),
      wheel({ deltaX: 1, deltaY: 38, wheelDeltaY: -114 }),
      wheel({ deltaY: 33, wheelDeltaY: -99 }),
    ])).toEqual(['zoom', 'pan', 'pan'])
  })

  it('pans with a two-finger scroll, including its momentum', () => {
    const interpret = createWheelInterpreter()
    expect(interpret(wheel({ deltaX: 2, deltaY: -1, wheelDeltaY: 3 }))).toEqual({ kind: 'pan', dx: 2, dy: -1 })
    // 滑得快时位移会恰好等于整格滚轮，不能中途变成缩放
    expect(interpret(wheel({ deltaY: 40, wheelDeltaY: -120 }))).toEqual({ kind: 'pan', dx: 0, dy: 40 })
    expect(interpret(wheel({ deltaY: 120, wheelDeltaY: -120 })).kind).toBe('pan')
  })

  it('treats a fast two-finger swipe as panning from its first event', () => {
    expect(kinds([wheel({ deltaY: 23, wheelDeltaY: -69 }), wheel({ deltaY: 80, wheelDeltaY: -240 })])).toEqual(['pan', 'pan'])
  })

  it('works without the non-standard wheelDeltaY', () => {
    expect(kinds([wheel({ deltaY: 2 })])).toEqual(['pan'])
    expect(kinds([wheel({ deltaY: 4.000244140625 })])).toEqual(['zoom'])
  })

  it('re-detects the device once the previous scroll has ended', () => {
    expect(kinds([
      wheel({ deltaY: 2, wheelDeltaY: -6 }),
      wheel({ deltaY: 100, wheelDeltaY: -120 }, 400),
      wheel({ deltaY: 1.5, wheelDeltaY: -4 }, 400),
    ])).toEqual(['pan', 'zoom', 'pan'])
  })

  it.each([
    // macOS 已换成横向；Windows / Linux 送到页面的仍是 deltaY
    ['macOS', { deltaX: 100 }],
    ['Windows', { deltaY: 100, wheelDeltaY: -120 }],
  ])('pans sideways with shift + mouse wheel on %s', (_platform, delta) => {
    const interpret = createWheelInterpreter()
    expect(interpret(wheel({ ...delta, shiftKey: true }))).toEqual({ kind: 'pan', dx: 100, dy: 0 })
    expect(interpret(wheel({ deltaY: 100, wheelDeltaY: -120 })).kind).toBe('zoom')
  })

  it('follows a Chromium / WebView2 pinch at the speed of the fingers', () => {
    const interpret = createWheelInterpreter()
    // Chromium 为捏合合成 deltaY = -100·ln(倍率)，wheelDeltaY 固定 ±120
    const steps = [1.02, 1.05, 1.1, 0.97]
    const scale = steps.reduce((total, step) => {
      const intent = interpret(wheel({ ctrlKey: true, deltaY: -100 * Math.log(step), wheelDeltaY: step > 1 ? 120 : -120 }))
      expect(intent).toMatchObject({ kind: 'zoom', continuous: true })
      return intent.kind === 'zoom' ? total * intent.factor : Number.NaN
    }, 1)
    expect(scale).toBeCloseTo(steps.reduce((a, b) => a * b, 1))
  })

  it.each([
    ['Windows, 3 lines', { deltaY: -100, wheelDeltaY: 120 }],
    ['Windows, 1 line', { deltaY: -33.33333206176758, wheelDeltaY: 120 }],
    ['Windows, 125% interface scale', { deltaY: -80, wheelDeltaY: 96 }],
    ['Windows, high resolution', { deltaY: -12.5, wheelDeltaY: 15 }],
    ['Linux', { deltaY: -40, wheelDeltaY: 120 }],
    ['macOS', { deltaY: -4.000244140625, wheelDeltaY: 12 }],
  ])('zooms a mouse wheel the same with ctrl or cmd held: %s', (_name, delta) => {
    const plain = createWheelInterpreter()(wheel(delta))
    expect(plain).toMatchObject({ kind: 'zoom', continuous: false })
    expect(createWheelInterpreter()(wheel({ ...delta, ctrlKey: true }))).toEqual(plain)
    expect(createWheelInterpreter()(wheel({ ...delta, metaKey: true }))).toEqual(plain)
  })

  it('follows fingers when scrolling on a trackpad with cmd held', () => {
    expect(createWheelInterpreter()(wheel({ deltaY: -3, wheelDeltaY: 9, metaKey: true }))).toMatchObject({ kind: 'zoom', continuous: true })
  })

  it('stays with a fast pinch whose merged updates are as large as a wheel notch', () => {
    const interpret = createWheelInterpreter()
    const pinch = (scale: number, gap?: number) => interpret(wheel({ ctrlKey: true, deltaY: -100 * Math.log(scale), wheelDeltaY: 120 }, gap))
    for (const scale of [1.1, 1.4, 2, 1.1]) {
      const intent = pinch(scale)
      expect(intent).toMatchObject({ kind: 'zoom', continuous: true })
      expect(intent.kind === 'zoom' && intent.factor).toBeCloseTo(scale)
    }
    // 松开后的 Ctrl + 真滚轮恢复普通步长
    const notch = { deltaY: -100, wheelDeltaY: 120 }
    expect(interpret(wheel({ ...notch, ctrlKey: true }, 400))).toEqual(createWheelInterpreter()(wheel(notch)))
  })

  it('keeps panning when a pinch turns into a two-finger scroll', () => {
    const interpret = createWheelInterpreter()
    interpret(wheel({ ctrlKey: true, deltaY: -5, wheelDeltaY: 120 }))
    expect(interpret(wheel({ deltaY: 120, wheelDeltaY: -120 })).kind).toBe('pan')
  })

  it('recognizes a pinch at other interface scales', () => {
    // 125% 界面缩放：合成事件的两个值都除以 1.25，仍能认出是捏合
    expect(createWheelInterpreter()(wheel({ ctrlKey: true, deltaY: -8, wheelDeltaY: 96 }))).toMatchObject({ kind: 'zoom', continuous: true })
    expect(createWheelInterpreter()(wheel({ ctrlKey: true, deltaY: 0, wheelDeltaY: 0 }))).toMatchObject({ kind: 'zoom', factor: 1 })
  })
})
