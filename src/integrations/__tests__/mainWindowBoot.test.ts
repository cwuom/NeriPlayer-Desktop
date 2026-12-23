// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { bootMainWindow, describeBootError, renderBootFailure } from '@/integrations/mainWindowBoot'

describe('bootMainWindow', () => {
  it('shows the window after a successful mount', async () => {
    const calls: string[] = []
    await bootMainWindow({
      mount: async () => { calls.push('mount') },
      show: async () => { calls.push('show') },
      onFailure: () => { calls.push('failure') },
    })
    expect(calls).toEqual(['mount', 'show'])
  })

  it('still shows the window when mounting throws, after reporting the error', async () => {
    const calls: string[] = []
    const error = new Error('settings hydrate exploded')
    const onFailure = vi.fn(() => { calls.push('failure') })
    await bootMainWindow({
      mount: async () => { throw error },
      show: async () => { calls.push('show') },
      onFailure,
    })
    expect(onFailure).toHaveBeenCalledWith(error)
    expect(calls).toEqual(['failure', 'show'])
  })

  it('shows the window even if the failure screen itself fails', async () => {
    const show = vi.fn(async () => {})
    await bootMainWindow({
      mount: async () => { throw new Error('mount failed') },
      show,
      onFailure: () => { throw new Error('fallback failed') },
    })
    expect(show).toHaveBeenCalledOnce()
  })

  it('reports the start as ready after the window is shown, even when mounting failed', async () => {
    for (const [mounted, mount] of [
      [true, async () => {}],
      [false, async () => { throw new Error('mount failed') }],
    ] as const) {
      const calls: unknown[] = []
      await bootMainWindow({
        mount,
        show: async () => { calls.push('show') },
        onFailure: () => { calls.push('failure') },
        ready: async (interfaceMounted) => { calls.push(interfaceMounted) },
      })
      expect(calls.slice(-2)).toEqual(['show', mounted])
    }
  })

  it('still reports ready when showing the window is refused, and swallows ready errors', async () => {
    const ready = vi.fn(async () => { throw new Error('startup_ready not registered') })
    await expect(bootMainWindow({
      mount: async () => {},
      show: async () => { throw new Error('window.show not allowed') },
      onFailure: () => {},
      ready,
    })).resolves.toBeUndefined()
    expect(ready).toHaveBeenCalledOnce()
  })

  it('keeps the window hidden when a launch at login asks to stay in the tray, and still reports ready', async () => {
    const calls: string[] = []
    await bootMainWindow({
      mount: async () => { calls.push('mount') },
      show: async () => { calls.push('show') },
      onFailure: () => { calls.push('failure') },
      ready: async () => { calls.push('ready') },
      stayInTray: async () => { calls.push('stay'); return true },
    })
    expect(calls).toEqual(['mount', 'stay', 'ready'])
  })

  it('shows the window when the launch does not stay in the tray or the question fails', async () => {
    for (const stayInTray of [async () => false, async () => { throw new Error('startup_stays_in_tray not registered') }]) {
      const show = vi.fn(async () => {})
      await bootMainWindow({ mount: async () => {}, show, onFailure: () => {}, stayInTray })
      expect(show).toHaveBeenCalledOnce()
    }
  })

  it('shows the failure screen instead of staying in the tray when mounting fails', async () => {
    const stayInTray = vi.fn(async () => true)
    const show = vi.fn(async () => {})
    await bootMainWindow({
      mount: async () => { throw new Error('mount failed') },
      show,
      onFailure: () => {},
      stayInTray,
    })
    expect(stayInTray).not.toHaveBeenCalled()
    expect(show).toHaveBeenCalledOnce()
  })

  it('does not reject when showing the window is refused', async () => {
    await expect(bootMainWindow({
      mount: async () => {},
      show: async () => { throw new Error('window.show not allowed') },
      onFailure: () => {},
    })).resolves.toBeUndefined()
  })
})

describe('describeBootError', () => {
  it('keeps the stack trace of errors', () => {
    const error = new TypeError('x is undefined')
    error.stack = 'TypeError: x is undefined\n    at mountMainWindow (main.ts:1:1)'
    expect(describeBootError(error)).toBe(error.stack)
  })

  it('adds the message when the stack does not carry it', () => {
    const error = new Error('chunk load failed')
    error.stack = '    at import (main.ts:2:2)'
    expect(describeBootError(error)).toBe('Error: chunk load failed\n    at import (main.ts:2:2)')
    error.stack = undefined
    expect(describeBootError(error)).toBe('Error: chunk load failed')
  })

  it('stringifies non-error rejections', () => {
    expect(describeBootError('IPC not allowed')).toBe('IPC not allowed')
  })
})

describe('renderBootFailure', () => {
  beforeEach(() => {
    document.body.innerHTML = '<div id="app"></div>'
  })

  it('replaces the empty mount point with a readable error and a reload button', () => {
    const root = document.getElementById('app')!
    expect(renderBootFailure(root, new Error('settings hydrate exploded'))).toBe(true)
    const alert = root.querySelector('[role="alert"]')!
    expect(alert.querySelector('h1')?.textContent).toContain('NeriPlayer')
    expect(alert.querySelector('pre')?.textContent).toContain('settings hydrate exploded')
    expect(alert.querySelector('button')?.textContent).toContain('Reload')
  })

  it('renders error text as text, never as markup', () => {
    const root = document.getElementById('app')!
    renderBootFailure(root, '<img src=x onerror=alert(1)>')
    expect(root.querySelector('img')).toBeNull()
    expect(root.querySelector('pre')?.textContent).toBe('<img src=x onerror=alert(1)>')
  })

  it('leaves an already mounted app alone', () => {
    const root = document.getElementById('app')!
    root.setAttribute('data-v-app', '')
    root.innerHTML = '<nav>working app</nav>'
    expect(renderBootFailure(root, new Error('late install step failed'))).toBe(false)
    expect(root.innerHTML).toBe('<nav>working app</nav>')
  })
})
