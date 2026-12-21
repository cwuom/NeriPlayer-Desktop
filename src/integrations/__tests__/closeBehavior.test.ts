import { beforeEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

import { closeHidesToTray } from '@/integrations/closeBehavior'

beforeEach(() => {
  invoke.mockReset()
})

describe('closeHidesToTray', () => {
  it('quits without asking the backend when close-to-tray is off', async () => {
    expect(await closeHidesToTray(false)).toBe(false)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('hides to the tray when the tray exists', async () => {
    invoke.mockResolvedValue(true)
    expect(await closeHidesToTray(true)).toBe(true)
    expect(invoke).toHaveBeenCalledWith('tray_available')
  })

  it('quits instead of hiding when the tray could not be created', async () => {
    invoke.mockResolvedValue(false)
    expect(await closeHidesToTray(true)).toBe(false)
  })

  it('keeps hiding to the tray when the backend cannot be asked', async () => {
    invoke.mockRejectedValue(new Error('command tray_available not found'))
    expect(await closeHidesToTray(true)).toBe(true)
  })

  it('asks again on every close because a Linux panel can come and go', async () => {
    invoke.mockResolvedValueOnce(true).mockResolvedValueOnce(false)
    expect(await closeHidesToTray(true)).toBe(true)
    expect(await closeHidesToTray(true)).toBe(false)
  })
})
