import { beforeEach, describe, expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(async (..._args: unknown[]): Promise<unknown> => undefined),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))

import {
  getGraphicsStatus,
  graphicsModeForcedByLaunch,
  graphicsOriginHintKey,
  graphicsRestartPending,
  setGraphicsMode,
  takeGraphicsNotice,
  type GraphicsStatus,
} from '@/modules/settings/graphicsMode'

function status(overrides: Partial<GraphicsStatus> = {}): GraphicsStatus {
  return {
    supported: true,
    savedMode: 'auto',
    savedOrigin: null,
    activeMode: 'auto',
    activeOrigin: 'default',
    lastFailure: null,
    ...overrides,
  }
}

describe('graphics mode IPC', () => {
  beforeEach(() => {
    mocks.invoke.mockReset()
    mocks.invoke.mockResolvedValue(undefined)
  })

  it('calls the registered backend commands', async () => {
    await getGraphicsStatus()
    await setGraphicsMode('compatibility', true)
    expect(mocks.invoke.mock.calls).toEqual([
      ['get_graphics_status'],
      ['set_graphics_mode', { mode: 'compatibility', restart: true }],
    ])
  })

  it('treats a failed notice lookup as no notice', async () => {
    mocks.invoke.mockRejectedValueOnce(new Error('command not found'))
    await expect(takeGraphicsNotice()).resolves.toBeNull()
    mocks.invoke.mockResolvedValueOnce('recovery')
    await expect(takeGraphicsNotice()).resolves.toBe('recovery')
    expect(mocks.invoke).toHaveBeenLastCalledWith('take_graphics_notice')
  })
})

describe('graphics mode status helpers', () => {
  it('asks for a restart only when the saved mode differs from the running one', () => {
    expect(graphicsRestartPending(status())).toBe(false)
    expect(graphicsRestartPending(status({ savedMode: 'compatibility', savedOrigin: 'user' }))).toBe(true)
    expect(graphicsRestartPending(status({ savedMode: 'auto', activeMode: 'compatibility', activeOrigin: 'recovery' }))).toBe(true)
  })

  it('does not promise a restart while a launch switch decides the mode', () => {
    const forced = status({ savedMode: 'auto', activeMode: 'compatibility', activeOrigin: 'commandLine' })
    expect(graphicsModeForcedByLaunch(forced)).toBe(true)
    expect(graphicsRestartPending(forced)).toBe(false)
    expect(graphicsOriginHintKey(forced)).toBe('settings.graphics_compat_forced')
    expect(graphicsModeForcedByLaunch(status({ activeOrigin: 'environment' }))).toBe(true)
  })

  it('explains how compatibility rendering was turned on', () => {
    expect(graphicsOriginHintKey(status())).toBeNull()
    expect(graphicsOriginHintKey(status({ activeMode: 'compatibility', activeOrigin: 'recovery' })))
      .toBe('settings.graphics_compat_by_recovery')
    expect(graphicsOriginHintKey(status({ activeMode: 'compatibility', activeOrigin: 'shiftKey' })))
      .toBe('settings.graphics_compat_by_shift')
    expect(graphicsOriginHintKey(status({ activeMode: 'compatibility', activeOrigin: 'user' }))).toBeNull()
  })
})
