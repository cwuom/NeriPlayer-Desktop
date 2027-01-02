import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive, toRefs } from 'vue'
import type { LyricsApiStatus } from '@/modules/lyricsApi/client'

const state = reactive({ localLyricsApiEnabled: true, localLyricsApiPort: 47832 })
const toast = { success: vi.fn(), error: vi.fn() }
const api = vi.hoisted(() => ({
  getLyricsApiStatus: vi.fn(), getLyricsApiToken: vi.fn(), onLyricsApiStatus: vi.fn(), resetLyricsApiToken: vi.fn(),
}))
const writeClipboardText = vi.hoisted(() => vi.fn())
const hooks = vi.hoisted(() => ({ mounted: async () => {}, unmount: () => {} }))

vi.mock('vue', async importOriginal => ({
  ...await importOriginal<typeof import('vue')>(),
  onMounted: (hook: () => Promise<void>) => { hooks.mounted = hook },
  onBeforeUnmount: (hook: () => void) => { hooks.unmount = hook },
}))
vi.mock('pinia', () => ({ storeToRefs: () => toRefs(state) }))
vi.mock('vue-i18n', () => ({
  useI18n: () => ({ t: (key: string, named?: object) => named ? `${key}${JSON.stringify(named)}` : key }),
}))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => state }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => toast }))
vi.mock('@/modules/lyricsApi/client', () => api)
vi.mock('@/utils/clipboard', () => ({ writeClipboardText }))
vi.mock('@/components/settings/settingsShared', () => ({ settingsLog: { error: vi.fn() } }))

const { useLyricsApiSetting } = await import('@/components/settings/lyrics/useLyricsApiSetting')

const running: LyricsApiStatus = { port: 47832, error: null }
let report: (status: LyricsApiStatus) => void
const unlisten = vi.fn()

describe('letting other apps read lyrics', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    Object.assign(state, { localLyricsApiEnabled: true, localLyricsApiPort: 47832 })
    api.getLyricsApiStatus.mockResolvedValue(running)
    api.getLyricsApiToken.mockResolvedValue('the-token')
    api.resetLyricsApiToken.mockResolvedValue(undefined)
    api.onLyricsApiStatus.mockImplementation(async (handler) => {
      report = handler
      return unlisten
    })
    writeClipboardText.mockResolvedValue(undefined)
  })

  async function open() {
    const setting = useLyricsApiSetting()
    await hooks.mounted()
    return setting
  }

  it('shows the address once the interface is running', async () => {
    const setting = await open()
    expect(setting.running.value).toBe(true)
    expect(setting.statusText.value).toBe('http://127.0.0.1:47832')
    hooks.unmount()
    expect(unlisten).toHaveBeenCalled()
  })

  it('waits for the new port and explains when it is taken', async () => {
    const setting = await open()
    const input = { value: '50000' } as HTMLInputElement
    setting.changePort(input)
    expect(state.localLyricsApiPort).toBe(50000)
    expect(setting.statusText.value).toBe('lyrics_api.starting')
    report({ port: null, error: 'port_in_use' })
    expect(setting.statusText.value).toBe('lyrics_api.port_in_use{"port":50000}')
    report({ port: 50000, error: null })
    expect(setting.statusText.value).toBe('http://127.0.0.1:50000')
  })

  it('still knows the state after a change that is taken back', async () => {
    // 180 毫秒内改回原值时设置不会保存，后端也就不会再报告一次
    const setting = await open()
    state.localLyricsApiEnabled = false
    state.localLyricsApiEnabled = true
    expect(setting.running.value).toBe(true)

    report({ port: null, error: 'port_in_use' })
    setting.changePort({ value: '50000' } as HTMLInputElement)
    expect(setting.statusText.value).toBe('lyrics_api.starting')
    expect(setting.status.value.error).toBeNull()
    setting.changePort({ value: '47832' } as HTMLInputElement)
    expect(setting.statusText.value).toBe('lyrics_api.port_in_use{"port":47832}')
  })

  it('keeps news that arrives while the first query is pending', async () => {
    api.getLyricsApiStatus.mockImplementation(async () => {
      report(running)
      return { port: null, error: null }
    })
    const setting = await open()
    expect(setting.running.value).toBe(true)
  })

  it('keeps the port when the input is not one', async () => {
    const setting = await open()
    for (const value of ['80', '70000', 'abc', '', '5000.5']) {
      const input = { value } as HTMLInputElement
      setting.changePort(input)
      expect(input.value).toBe('47832')
      expect(setting.portInvalid.value).toBe(true)
    }
    expect(state.localLyricsApiPort).toBe(47832)
    setting.changePort({ value: '47833' } as HTMLInputElement)
    expect(setting.portInvalid.value).toBe(false)
  })

  it('reads the token only when it is copied', async () => {
    const setting = await open()
    expect(api.getLyricsApiToken).not.toHaveBeenCalled()
    await setting.copyToken()
    expect(writeClipboardText).toHaveBeenCalledWith('the-token')
    expect(toast.success).toHaveBeenCalledWith('lyrics_api.token_copied')

    api.getLyricsApiToken.mockRejectedValueOnce(new Error('locked'))
    await setting.copyToken()
    expect(toast.error).toHaveBeenCalledWith('lyrics_api.copy_failed')
  })

  it('closes the question and reports whether the token was replaced', async () => {
    const setting = await open()
    setting.confirmingReset.value = true
    await setting.resetToken()
    expect(setting.confirmingReset.value).toBe(false)
    expect(toast.success).toHaveBeenCalledWith('lyrics_api.reset_done')

    api.resetLyricsApiToken.mockRejectedValueOnce(new Error('disk full'))
    await setting.resetToken()
    expect(toast.error).toHaveBeenCalledWith('lyrics_api.reset_failed')
    expect(setting.resetting.value).toBe(false)
  })
})
