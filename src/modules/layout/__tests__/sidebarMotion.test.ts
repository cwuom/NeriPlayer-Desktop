import { beforeEach, describe, expect, it, vi } from 'vitest'

interface FakeAnimation { state: string, cancel: () => void, pause: () => void, play: () => void }

let animateSidebarShift: typeof import('@/modules/layout/sidebarMotion').animateSidebarShift
let frames: FrameRequestCallback[] = []
function nextFrame() {
  const due = frames
  frames = []
  due.forEach(callback => callback(0))
}

beforeEach(async () => {
  frames = []
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback))
  vi.resetModules()
  ;({ animateSidebarShift } = await import('@/modules/layout/sidebarMotion'))
  return () => vi.unstubAllGlobals()
})

function target() {
  const animations: FakeAnimation[] = []
  const animate = vi.fn((_keyframes: Keyframe[], _timing: KeyframeAnimationOptions) => {
    const animation: FakeAnimation = {
      state: 'running',
      cancel: () => { animation.state = 'idle' },
      pause: () => { animation.state = 'paused' },
      play: () => { animation.state = 'running' },
    }
    animations.push(animation)
    return animation
  })
  return { animations, animate, el: { animate } as unknown as HTMLElement }
}

describe('sidebar shift', () => {
  it('moves the content with transform only, in step with the sidebar and the mini player', () => {
    const nav = target(), content = target(), miniPlayer = target()
    animateSidebarShift({ from: 228, to: 68, nav: nav.el, content: content.el, miniPlayer: miniPlayer.el })
    expect(content.animate.mock.calls[0][0]).toEqual([{ transform: 'translateX(160px)' }, { transform: 'translateX(0)' }])
    expect(nav.animate.mock.calls[0][0]).toEqual([{ width: '228px' }, { width: '68px' }])
    expect(miniPlayer.animate.mock.calls[0][0]).toEqual([{ left: '228px' }, { left: '68px' }])
    expect(content.animate.mock.calls[0][1]).toEqual(nav.animate.mock.calls[0][1])
    expect(miniPlayer.animate.mock.calls[0][1]).toEqual(nav.animate.mock.calls[0][1])
  })

  it('holds the starting position until the relayout frame is painted', () => {
    const nav = target(), content = target()
    animateSidebarShift({ from: 228, to: 68, nav: nav.el, content: content.el })
    nextFrame()
    expect(content.animations[0].state).toBe('paused')
    nextFrame()
    expect([nav.animations[0].state, content.animations[0].state]).toEqual(['running', 'running'])
  })

  it('continues from the visible width when reversed and never revives the replaced motion', () => {
    const nav = target(), content = target()
    animateSidebarShift({ from: 228, to: 68, nav: nav.el, content: content.el })
    animateSidebarShift({ from: 120, to: 228, nav: nav.el, content: content.el })
    nextFrame()
    nextFrame()
    expect(content.animations.map(animation => animation.state)).toEqual(['idle', 'running'])
    expect(content.animate.mock.calls[1][0][0]).toEqual({ transform: 'translateX(-108px)' })
  })

  it('drops the running motion when a drag takes over', () => {
    const nav = target(), content = target()
    animateSidebarShift({ from: 68, to: 228, nav: nav.el, content: content.el })
    animateSidebarShift({ from: 150, to: 240, nav: nav.el, content: content.el }, true)
    nextFrame()
    nextFrame()
    expect([...nav.animations, ...content.animations].map(animation => animation.state)).toEqual(['idle', 'idle'])
  })

  it('jumps to the new layout when motion is off, nothing moved, or Web Animations are missing', () => {
    const nav = target(), content = target()
    animateSidebarShift({ from: 228, to: 68, nav: nav.el, content: content.el }, true)
    animateSidebarShift({ from: 68, to: 68, nav: nav.el, content: content.el })
    expect(content.animate).not.toHaveBeenCalled()
    const old = {} as HTMLElement
    expect(() => animateSidebarShift({ from: 228, to: 68, nav: old, content: old })).not.toThrow()
  })
})
