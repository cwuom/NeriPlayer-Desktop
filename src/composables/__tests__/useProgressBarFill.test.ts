import { describe, expect, it } from 'vitest'
import { createProgressBarWriter, nextPixelPositionMs, snapProgressToPixels } from '../useProgressBarFill'

const element = () => ({ style: { transform: '' } })

describe('snapProgressToPixels', () => {
  it('rounds to the nearest device pixel of the track', () => {
    expect(snapProgressToPixels(0.5004, 1000, 1)).toBe(0.5)
    expect(snapProgressToPixels(0.5006, 1000, 1)).toBe(0.501)
    // 高分屏一个 CSS 像素里有两个物理像素
    expect(snapProgressToPixels(0.50026, 1000, 2)).toBe(0.5005)
  })

  it('clamps and tolerates an unknown track width', () => {
    expect(snapProgressToPixels(1.4, 1000, 1)).toBe(1)
    expect(snapProgressToPixels(-0.2, 1000, 1)).toBe(0)
    expect(snapProgressToPixels(Number.NaN, 1000, 1)).toBe(0)
    expect(snapProgressToPixels(0.12345, 0, 1)).toBe(0.12345)
    expect(snapProgressToPixels(0.5, 1000, 0)).toBe(0.5)
  })

  it('never passes the track ends when the physical width is fractional', () => {
    // 1002 CSS px × 1.25 = 1252.5 个物理像素：直接取整会得到 1253 / 1252.5 > 1
    expect(snapProgressToPixels(1, 1002, 1.25)).toBe(1)
    expect(snapProgressToPixels(0.9999, 1002, 1.25)).toBeLessThanOrEqual(1)
    expect(snapProgressToPixels(0.99999, 1003, 1.25)).toBeLessThanOrEqual(1)
    expect(snapProgressToPixels(0, 1002, 1.25)).toBe(0)
    expect(snapProgressToPixels(0.0001, 1002, 1.25)).toBeGreaterThanOrEqual(0)
    // 中间位置仍对齐到物理像素
    expect(snapProgressToPixels(0.5, 1002, 1.25) * 1252.5).toBeCloseTo(626, 9)
  })
})

describe('createProgressBarWriter', () => {
  it('writes only when the bar moves a whole pixel', () => {
    const write = createProgressBarWriter()
    const fill = element()
    const thumb = element()
    // 3 分钟的歌、1000 px 的进度条，60 fps 播放 1 秒
    let writes = 0
    for (let frame = 0; frame <= 60; frame++) {
      const progress = (30_000 + (frame * 1000) / 60) / 180_000
      if (write(progress, 1000, 1, fill, thumb)) writes++
    }
    expect(writes).toBeLessThanOrEqual(7)
    expect(writes).toBeGreaterThanOrEqual(5)
    expect(fill.style.transform).toBe(`scaleX(${Math.round((31_000 / 180_000) * 1000) / 1000})`)
    expect(thumb.style.transform).toBe(`translateX(${(Math.round((31_000 / 180_000) * 1000) / 1000) * 100}%)`)
  })

  it('writes again when the elements are replaced', () => {
    const write = createProgressBarWriter()
    expect(write(0.25, 1000, 1, element(), element())).toBe(true)
    const fill = element()
    expect(write(0.25, 1000, 1, fill, undefined)).toBe(true)
    expect(fill.style.transform).toBe('scaleX(0.25)')
    expect(write(0.25, 1000, 1, fill, undefined)).toBe(false)
  })

  it('follows seeks and drags in both directions', () => {
    const write = createProgressBarWriter()
    const fill = element()
    write(0.8, 500, 1, fill, null)
    expect(write(0.1, 500, 1, fill, null)).toBe(true)
    expect(fill.style.transform).toBe('scaleX(0.1)')
    expect(write(1, 500, 1, fill, null)).toBe(true)
    expect(fill.style.transform).toBe('scaleX(1)')
  })
})

describe('nextPixelPositionMs', () => {
  it('names the position where the snapped bar moves next', () => {
    const durationMs = 180_000
    for (const [width, ratio] of [[1000, 1], [1002, 1.25], [1440, 2]]) {
      const shown = (positionMs: number) => snapProgressToPixels(positionMs / durationMs, width, ratio)
      for (const positionMs of [0, 40, 12_345, 90_000, 179_000]) {
        const next = nextPixelPositionMs(positionMs, durationMs, width, ratio)
        expect(next).toBeGreaterThanOrEqual(positionMs)
        expect(shown(next - 0.01)).toBe(shown(positionMs))
        expect(shown(next + 0.01)).toBeGreaterThan(shown(positionMs))
      }
    }
  })

  it('asks for the next frame while the track width or the duration is unknown', () => {
    expect(nextPixelPositionMs(5000, 180_000, 0, 2)).toBe(5000)
    expect(nextPixelPositionMs(5000, 0, 1000, 2)).toBe(5000)
  })
})
