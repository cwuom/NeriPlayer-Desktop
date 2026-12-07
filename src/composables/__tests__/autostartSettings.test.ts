import { beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'
import type { AutostartStatus } from '@/modules/settings/autostart'

const getAutostartStatus = vi.fn<() => Promise<AutostartStatus>>()
const setAutostartEnabled = vi.fn<(enabled: boolean) => Promise<AutostartStatus>>()
const toastError = vi.fn()

vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: toastError }) }))
vi.mock('@/modules/settings/autostart', () => ({ getAutostartStatus, setAutostartEnabled }))

const { useAutostartSettings } = await import('@/composables/useAutostartSettings')

async function loaded(status: AutostartStatus) {
  getAutostartStatus.mockResolvedValueOnce(status)
  const settings = useAutostartSettings()
  await vi.waitFor(() => expect(getAutostartStatus).toHaveBeenCalled())
  await nextTick()
  return settings
}

describe('launch at startup toggle', () => {
  beforeEach(() => {
    getAutostartStatus.mockReset()
    setAutostartEnabled.mockReset()
    toastError.mockReset()
  })

  it('shows what the system has registered', async () => {
    const settings = await loaded({ supported: true, enabled: true })
    expect(settings.autostartSupported.value).toBe(true)
    expect(settings.autostartEnabled.value).toBe(true)
  })

  it('stays hidden when the package cannot register autostart or the status cannot be read', async () => {
    expect((await loaded({ supported: false, enabled: false })).autostartSupported.value).toBe(false)

    getAutostartStatus.mockRejectedValueOnce(new Error('registry unavailable'))
    const settings = useAutostartSettings()
    await vi.waitFor(() => expect(getAutostartStatus).toHaveBeenCalledTimes(2))
    expect(settings.autostartSupported.value).toBe(false)
  })

  it('switches at once and then shows the state the system reports back', async () => {
    const settings = await loaded({ supported: true, enabled: false })
    let finish: (status: AutostartStatus) => void = () => {}
    setAutostartEnabled.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve }))

    const change = settings.changeAutostart(true)
    expect(settings.autostartEnabled.value).toBe(true)
    expect(settings.autostartBusy.value).toBe(true)
    // 系统没让开（比如组策略），以系统读回的为准
    finish({ supported: true, enabled: false })
    await change

    expect(setAutostartEnabled).toHaveBeenCalledWith(true)
    expect(settings.autostartEnabled.value).toBe(false)
    expect(settings.autostartBusy.value).toBe(false)
    expect(toastError).toHaveBeenCalledWith('settings.autostart_blocked')
  })

  it('does not complain when the system takes the change', async () => {
    const settings = await loaded({ supported: true, enabled: false })
    setAutostartEnabled.mockResolvedValueOnce({ supported: true, enabled: true })

    await settings.changeAutostart(true)

    expect(settings.autostartEnabled.value).toBe(true)
    expect(toastError).not.toHaveBeenCalled()
  })

  it('asks the system again after a failure and reports it', async () => {
    const settings = await loaded({ supported: true, enabled: true })
    setAutostartEnabled.mockRejectedValueOnce(new Error('access denied'))
    getAutostartStatus.mockResolvedValueOnce({ supported: true, enabled: true })

    await settings.changeAutostart(false)

    expect(getAutostartStatus).toHaveBeenCalledTimes(2)
    expect(settings.autostartEnabled.value).toBe(true)
    expect(toastError).toHaveBeenCalledWith('settings.autostart_failed')
    expect(settings.autostartBusy.value).toBe(false)
  })

  it('shows a half-written entry as the system now has it', async () => {
    const settings = await loaded({ supported: true, enabled: false })
    // Windows 写了 Run 项，却没写成任务管理器的启用记录
    setAutostartEnabled.mockRejectedValueOnce(new Error('StartupApproved: access denied'))
    getAutostartStatus.mockResolvedValueOnce({ supported: true, enabled: true })

    await settings.changeAutostart(true)

    expect(settings.autostartEnabled.value).toBe(true)
    expect(toastError).toHaveBeenCalledWith('settings.autostart_failed')
  })

  it('keeps the last known state when asking again fails too', async () => {
    const settings = await loaded({ supported: true, enabled: true })
    setAutostartEnabled.mockRejectedValueOnce(new Error('registry unavailable'))
    getAutostartStatus.mockRejectedValueOnce(new Error('registry unavailable'))

    await settings.changeAutostart(false)

    expect(settings.autostartSupported.value).toBe(true)
    expect(settings.autostartEnabled.value).toBe(true)
    expect(settings.autostartBusy.value).toBe(false)
  })

  it('ignores clicks while a change is in flight, no-op toggles, and toggles before the status is known', async () => {
    getAutostartStatus.mockReturnValueOnce(new Promise(() => {}))
    const unknown = useAutostartSettings()
    await unknown.changeAutostart(true)
    expect(setAutostartEnabled).not.toHaveBeenCalled()

    const settings = await loaded({ supported: true, enabled: false })
    let finish: (status: AutostartStatus) => void = () => {}
    setAutostartEnabled.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve }))
    const first = settings.changeAutostart(true)
    await settings.changeAutostart(false)
    finish({ supported: true, enabled: true })
    await first
    await settings.changeAutostart(true)

    expect(setAutostartEnabled).toHaveBeenCalledTimes(1)
    expect(settings.autostartEnabled.value).toBe(true)
  })
})
