// @vitest-environment happy-dom
import { readFileSync } from 'node:fs'
import { beforeEach, expect, it, vi } from 'vitest'

const script = readFileSync('public/theme-init.js', 'utf8')
const invoke = vi.fn(async () => {})
const root = () => document.getElementById('app')!

function load(search = '', getItem: () => string | null = () => null): (event: Partial<ErrorEvent>) => void {
  let onError: ((event: Partial<ErrorEvent>) => void) | undefined
  const fakeWindow = {
    matchMedia: () => ({ matches: false }),
    addEventListener: (_type: string, listener: (event: Partial<ErrorEvent>) => void) => { onError = listener },
    __TAURI_INTERNALS__: { invoke },
  }
  new Function('window', 'location', 'localStorage', script)(fakeWindow, { search }, { getItem })
  return event => onError?.(event)
}

beforeEach(() => {
  invoke.mockClear()
  document.documentElement.removeAttribute('data-boot')
  document.body.innerHTML = '<div id="app"></div>'
})

it('explains a main script that fails before the app can handle it, and shows the hidden window', () => {
  const fail = load()
  fail({ message: '' })
  expect(root().childElementCount).toBe(0)

  const error = new SyntaxError('Invalid regular expression')
  fail({ message: 'SyntaxError: Invalid regular expression', error, filename: 'index.js', lineno: 1, colno: 9 })
  expect(root().querySelector('[role=alert]')?.textContent).toContain('SyntaxError: Invalid regular expression')
  expect(root().textContent).toContain('index.js:1:9')
  expect(invoke.mock.calls).toEqual([['plugin:window|show', { label: 'main' }], ['startup_ready', { failed: true }]])

  fail({ message: 'second error' })
  expect(root().textContent).not.toContain('second error')
})

it('still explains the failure when storage is disabled', () => {
  const logged = vi.spyOn(console, 'error').mockImplementation(() => {})
  const fail = load('', () => { throw new Error('SecurityError') })
  fail({ message: 'SecurityError: The operation is insecure.' })
  expect(root().textContent).toContain('SecurityError: The operation is insecure.')
  logged.mockRestore()
})

it('leaves later errors to the app and stays out of the auxiliary windows', () => {
  const fail = load()
  document.documentElement.setAttribute('data-boot', 'started')
  fail({ message: 'late' })
  document.documentElement.removeAttribute('data-boot')
  load('?window=desktop-lyrics')({ message: 'lyrics' })
  expect(root().childElementCount).toBe(0)
  expect(invoke).not.toHaveBeenCalled()
})
