import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { centeredSquare, CoverPicture } from '../coverPicture'

class FakeImage {
  static made: FakeImage[] = []
  onload: (() => void) | null = null
  crossOrigin: string | null = null
  naturalWidth = 200
  naturalHeight = 100
  src = ''
  constructor() { FakeImage.made.push(this) }
}

describe('cover for shaders', () => {
  const drawImage = vi.fn()
  beforeEach(() => {
    FakeImage.made = []
    drawImage.mockClear()
    vi.stubGlobal('Image', FakeImage)
    vi.stubGlobal('document', { createElement: () => ({ getContext: () => ({ drawImage, clearRect: () => {}, globalAlpha: 1 }) }) })
  })
  afterEach(() => vi.unstubAllGlobals())

  it('takes the square in the middle', () => {
    expect(centeredSquare(200, 100)).toEqual([50, 0, 100])
    expect(centeredSquare(100, 200)).toEqual([0, 50, 100])
  })

  it('shows the first cover at once and fades to the next', () => {
    const cover = new CoverPicture()
    const ready = vi.fn()
    expect(cover.advance(1)).toBeNull()
    cover.load('https://a/1.jpg', ready)
    cover.load('https://a/1.jpg', ready)
    expect(FakeImage.made).toHaveLength(1)
    expect(FakeImage.made[0].crossOrigin).toBe('anonymous')
    expect(cover.isReady).toBe(false)
    FakeImage.made[0].onload!()
    expect([ready.mock.calls.length, cover.isReady, cover.isFading]).toEqual([1, true, false])
    expect(cover.advance(0)).not.toBeNull()
    expect(cover.advance(0)).toBeNull()

    cover.load('data:image/png;base64,x', ready)
    expect(FakeImage.made[1].crossOrigin).toBeNull()
    FakeImage.made[1].onload!()
    expect(cover.isFading).toBe(true)
    expect(cover.advance(0.2)).not.toBeNull()
    expect(cover.advance(0.2)).not.toBeNull()
    expect(cover.isFading).toBe(false)
    expect(cover.advance(0.2)).toBeNull()
    cover.again()
    expect(cover.advance(0)).not.toBeNull()
  })

  it('ignores a cover that arrives too late', () => {
    const cover = new CoverPicture()
    cover.load('https://a/1.jpg', () => {})
    cover.load('', () => {})
    FakeImage.made[0].onload!()
    expect(cover.isReady).toBe(false)
  })
})
