// @vitest-environment happy-dom
import { afterEach, describe, expect, it } from 'vitest'
import { blurAfterDrag, muteToggledVolume } from '../volume'

describe('mute button', () => {
  it('returns to the level from before muting', () => {
    expect(muteToggledVolume(0.35)).toBe(0)
    expect(muteToggledVolume(0)).toBe(0.35)
    expect(muteToggledVolume(0.8)).toBe(0)
    expect(muteToggledVolume(0)).toBe(0.8)
  })
})

describe('volume slider focus', () => {
  afterEach(() => { document.body.innerHTML = '' })

  function slider() {
    const input = document.body.appendChild(document.createElement('input'))
    input.type = 'range'
    input.addEventListener('pointerdown', blurAfterDrag)
    return input
  }

  it.each(['pointerup', 'pointercancel'])('gives the focus back once the drag ends with %s', end => {
    const input = slider()
    input.dispatchEvent(new PointerEvent('pointerdown'))
    input.focus()
    expect(document.activeElement).toBe(input)
    window.dispatchEvent(new PointerEvent(end))
    expect(document.activeElement).not.toBe(input)
  })

  it('keeps a focus that came from the keyboard', () => {
    const input = slider()
    input.dispatchEvent(new PointerEvent('pointerdown'))
    window.dispatchEvent(new PointerEvent('pointerup'))
    input.focus()
    window.dispatchEvent(new PointerEvent('pointerup'))
    expect(document.activeElement).toBe(input)
  })
})
