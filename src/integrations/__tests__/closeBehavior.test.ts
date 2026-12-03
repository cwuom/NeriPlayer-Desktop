import { beforeEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.fn()
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

async function loadCloseHidesToTray() {
  // 模块里缓存了托盘查询结果，每个用例重新加载一份
  vi.resetModules()
  return (await import('@/integrations/closeBehavior')).closeHidesToTray
}

beforeEach(() => {
  invoke.mockReset()
})

describe('closeHidesToTray', () => {
  it('quits without asking the backend when close-to-tray is off', async () => {
    const closeHidesToTray = await loadCloseHidesToTray()
    expect(await closeHidesToTray(false)).toBe(false)
    expect(invoke).not.toHaveBeenCalled()
  })

  it('hides to the tray when the tray exists', async () => {
    invoke.mockResolvedValue(true)
    const closeHidesToTray = await loadCloseHidesToTray()
    expect(await closeHidesToTray(true)).toBe(true)
    expect(invoke).toHaveBeenCalledWith('tray_available')
  })

  it('quits instead of hiding when the tray could not be created', async () => {
    invoke.mockResolvedValue(false)
    const closeHidesToTray = await loadCloseHidesToTray()
    expect(await closeHidesToTray(true)).toBe(false)
  })

  it('keeps hiding to the tray when the backend cannot be asked', async () => {
    invoke.mockRejectedValue(new Error('command tray_available not found'))
    const closeHidesToTray = await loadCloseHidesToTray()
    expect(await closeHidesToTray(true)).toBe(true)
  })

  it('asks the backend only once', async () => {
    invoke.mockResolvedValue(false)
    const closeHidesToTray = await loadCloseHidesToTray()
    await closeHidesToTray(true)
    await closeHidesToTray(true)
    expect(invoke).toHaveBeenCalledOnce()
  })
})
