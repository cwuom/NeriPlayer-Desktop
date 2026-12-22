// @vitest-environment happy-dom
import { readFileSync } from 'node:fs'
import { expect, it, vi } from 'vitest'

const script = readFileSync('public/webkit-compat.js', 'utf8')

/** 在缺了这些接口的环境里跑一遍脚本，返回脚本补上的全局对象 */
function install(overrides: Record<string, unknown>) {
  const fakeWindow = { addEventListener: vi.fn(), removeEventListener: vi.fn(), ...overrides } as Record<string, unknown>
  const names = ['EventTarget', 'Blob', 'Element']
  new Function('window', ...names, script)(fakeWindow, ...names.map(name => overrides[name]))
  return fakeWindow
}

const present = {
  EventTarget, ResizeObserver: class {},
  Blob: class { arrayBuffer() {} }, Element: class { animate() {} },
}

it('leaves an engine that has everything alone', () => {
  const before = { arrayBuffer: present.Blob.prototype.arrayBuffer, animate: present.Element.prototype.animate }
  const installed = install({ ...present })
  expect(installed.EventTarget).toBe(EventTarget)
  expect(installed.ResizeObserver).toBe(present.ResizeObserver)
  expect(present.Blob.prototype.arrayBuffer).toBe(before.arrayBuffer)
  expect(present.Element.prototype.animate).toBe(before.animate)
})

it('lets classes extend EventTarget when the engine cannot construct it', () => {
  class Sealed { constructor() { throw new TypeError('Illegal constructor') } }
  const Base = install({ ...present, EventTarget: Sealed }).EventTarget as typeof EventTarget
  class Player extends Base { name = 'lyrics' }
  const [first, second] = [new Player(), new Player()]
  const heard = vi.fn()
  first.addEventListener('line-click', heard)
  second.dispatchEvent(new Event('line-click'))
  expect(heard).not.toHaveBeenCalled()
  first.dispatchEvent(new Event('line-click'))
  expect(heard).toHaveBeenCalledOnce()
  first.removeEventListener('line-click', heard)
  first.dispatchEvent(new Event('line-click'))
  expect(heard).toHaveBeenCalledOnce()
  expect(Object.keys(first)).toEqual(['name'])
})

it('reports sizes once and on window resize without ResizeObserver', async () => {
  const installed = install({ ...present, ResizeObserver: undefined })
  const report = vi.fn()
  const observer = new (installed.ResizeObserver as typeof ResizeObserver)(report)
  const element = document.createElement('div')
  observer.observe(element)
  await new Promise(resolve => requestAnimationFrame(resolve))
  expect(report).toHaveBeenCalledOnce()
  expect(report.mock.calls[0][0][0].target).toBe(element)
  const onResize = vi.mocked(installed.addEventListener as (type: string, listener: () => void) => void).mock.calls[0][1]
  onResize()
  expect(report).toHaveBeenCalledTimes(2)
  observer.disconnect()
  onResize()
  expect(report).toHaveBeenCalledTimes(2)
  expect(installed.removeEventListener).toHaveBeenCalledWith('resize', onResize)
})

it('measures each observed element once, however many are added', async () => {
  const installed = install({ ...present, ResizeObserver: undefined })
  const report = vi.fn()
  const observer = new (installed.ResizeObserver as typeof ResizeObserver)(report)
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve))
  const lines = Array.from({ length: 50 }, () => document.createElement('div'))
  const measured = lines.map(line => vi.spyOn(line, 'getBoundingClientRect'))
  lines.forEach(line => observer.observe(line))
  observer.unobserve(lines[49])
  await frame()
  expect(report).toHaveBeenCalledOnce()
  expect(report.mock.calls[0][0]).toHaveLength(49)

  observer.observe(document.createElement('div'))
  await frame()
  expect(report.mock.calls[1][0]).toHaveLength(1)
  expect(measured.map(spy => spy.mock.calls.length)).toEqual([...Array(49).fill(1), 0])
})

it('finishes animations at once when the engine has none, so page transitions still end', async () => {
  class PlainElement { animate?: Element['animate'] }
  install({ ...present, Element: PlainElement })
  const animation = new PlainElement().animate!([], 300)
  const onfinish = vi.fn()
  animation.onfinish = onfinish
  await animation.finished
  await Promise.resolve()
  expect(onfinish).toHaveBeenCalledOnce()
  expect(() => animation.cancel()).not.toThrow()
})
