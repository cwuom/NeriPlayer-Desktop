import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive, toRefs } from 'vue'
import type { SettingsIpc } from '@/components/settings/settingsShared'
import type { NetworkEndpoints } from '@/modules/settings/networkRoute'

const state = reactive({
  bypassProxy: true,
  networkProxyEndpoint: '',
  networkDohEndpoint: '',
  internationalizationEnabled: false,
  ltNickname: '',
})
const toastError = vi.fn()

vi.mock('pinia', () => ({ storeToRefs: () => toRefs(state) }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => state }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: toastError, show: vi.fn(), success: vi.fn() }) }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: () => ({}) }))
vi.mock('@/stores/listenTogether/protocol', () => ({ isValidLtNickname: () => true }))

const { CUSTOM_DOH, useNetworkSettings } = await import('@/components/settings/useNetworkSettings')

function ipcWith(setNetworkEndpoints: SettingsIpc['setNetworkEndpoints']) {
  return { setNetworkEndpoints } as unknown as SettingsIpc
}

describe('custom proxy and DNS over HTTPS settings', () => {
  beforeEach(() => {
    state.networkProxyEndpoint = ''
    state.networkDohEndpoint = ''
    toastError.mockReset()
  })

  it('opens the proxy dialog with the saved endpoint split into its fields', () => {
    state.networkProxyEndpoint = 'socks5://[::1]:1080'
    const settings = useNetworkSettings(ipcWith(vi.fn()))
    expect(settings.customProxy.value?.uri).toBe('socks5://[::1]:1080')

    settings.openProxyDialog()

    expect(settings.showProxyDialog.value).toBe(true)
    expect(settings.proxyChoice.value).toBe('socks5')
    expect(settings.proxyHost.value).toBe('::1')
    expect(settings.proxyPort.value).toBe('1080')
    expect(settings.pendingProxyEndpoint.value).toBe('socks5://[::1]:1080')
  })

  it('stores the normalized proxy returned by the backend and keeps the DoH choice', async () => {
    state.networkDohEndpoint = 'https://dns.google/dns-query'
    const apply = vi.fn(async (proxyEndpoint: string, dohEndpoint: string) => ({ proxyEndpoint, dohEndpoint }))
    const settings = useNetworkSettings(ipcWith(apply))
    settings.openProxyDialog()
    settings.proxyChoice.value = 'http'
    settings.proxyHost.value = ' 代理.example '
    settings.proxyPort.value = '8080'

    await settings.saveProxyEndpoint()

    expect(apply).toHaveBeenCalledWith('http://xn--mnq481g.example:8080', 'https://dns.google/dns-query')
    expect(state.networkProxyEndpoint).toBe('http://xn--mnq481g.example:8080')
    expect(settings.showProxyDialog.value).toBe(false)
  })

  it('does not save an invalid proxy and keeps the previous value when the backend refuses', async () => {
    state.networkProxyEndpoint = 'http://127.0.0.1:7890'
    const apply = vi.fn(async () => { throw new Error('invalid proxy endpoint') })
    const settings = useNetworkSettings(ipcWith(apply))
    settings.openProxyDialog()
    settings.proxyPort.value = '65536'
    expect(settings.pendingProxyEndpoint.value).toBeNull()
    await settings.saveProxyEndpoint()
    expect(apply).not.toHaveBeenCalled()

    settings.proxyChoice.value = 'off'
    await settings.saveProxyEndpoint()

    expect(apply).toHaveBeenCalledWith('', '')
    expect(state.networkProxyEndpoint).toBe('http://127.0.0.1:7890')
    expect(toastError).toHaveBeenCalledWith('settings.network_apply_failed')
    expect(settings.showProxyDialog.value).toBe(true)
    expect(settings.networkApplying.value).toBe(false)
  })

  it('leaves a dialog opened while an earlier save was applying open with its draft', async () => {
    const finishes: Array<(value: NetworkEndpoints) => void> = []
    const apply = vi.fn(() => new Promise<NetworkEndpoints>(resolve => finishes.push(resolve)))
    const settings = useNetworkSettings(ipcWith(apply))
    settings.openProxyDialog()
    settings.proxyChoice.value = 'http'
    settings.proxyHost.value = 'proxy.example'
    const savingProxy = settings.saveProxyEndpoint()

    // 等待期间取消代理对话框，转去编辑 DoH
    settings.showProxyDialog.value = false
    settings.openDohDialog()
    settings.dohChoice.value = CUSTOM_DOH
    settings.dohCustomUrl.value = 'https://doh.example.net/abc'
    finishes[0]({ proxyEndpoint: 'http://proxy.example:8080', dohEndpoint: '' })
    await savingProxy

    expect(state.networkProxyEndpoint).toBe('http://proxy.example:8080')
    expect(settings.showDohDialog.value).toBe(true)
    expect(settings.dohCustomUrl.value).toBe('https://doh.example.net/abc')
    expect(settings.networkApplying.value).toBe(false)

    // 同一个对话框关掉再打开也一样
    const savingDoh = settings.saveDohEndpoint()
    settings.showDohDialog.value = false
    settings.openDohDialog()
    finishes[1]({ proxyEndpoint: 'http://proxy.example:8080', dohEndpoint: 'https://doh.example.net/abc' })
    await savingDoh

    expect(state.networkDohEndpoint).toBe('https://doh.example.net/abc')
    expect(settings.showDohDialog.value).toBe(true)
  })

  it('refreshes an untouched draft reopened while the save was applying', async () => {
    const finishes: Array<(value: NetworkEndpoints) => void> = []
    const apply = vi.fn(() => new Promise<NetworkEndpoints>(resolve => finishes.push(resolve)))
    const settings = useNetworkSettings(ipcWith(apply))
    settings.openDohDialog()
    settings.dohChoice.value = 'https://dns.google/dns-query'
    const savingDoh = settings.saveDohEndpoint()

    // 等待期间取消再打开：草稿按旧设置填成系统 DNS，用户没动它
    settings.showDohDialog.value = false
    settings.openDohDialog()
    expect(settings.dohChoice.value).toBe('')
    finishes[0]({ proxyEndpoint: '', dohEndpoint: 'https://dns.google/dns-query' })
    await savingDoh

    expect(settings.showDohDialog.value).toBe(true)
    expect(settings.dohChoice.value).toBe('https://dns.google/dns-query')
    expect(settings.pendingDohEndpoint.value).toBe('https://dns.google/dns-query')

    // 代理对话框同理
    settings.showDohDialog.value = false
    settings.openProxyDialog()
    settings.proxyChoice.value = 'socks5'
    settings.proxyHost.value = '127.0.0.1'
    settings.proxyPort.value = '1080'
    const savingProxy = settings.saveProxyEndpoint()
    settings.showProxyDialog.value = false
    settings.openProxyDialog()
    expect(settings.pendingProxyEndpoint.value).toBe('')
    finishes[1]({ proxyEndpoint: 'socks5://127.0.0.1:1080', dohEndpoint: 'https://dns.google/dns-query' })
    await savingProxy

    expect(settings.showProxyDialog.value).toBe(true)
    expect(settings.pendingProxyEndpoint.value).toBe('socks5://127.0.0.1:1080')
  })

  it('keeps a draft the user edited after reopening', async () => {
    const finishes: Array<(value: NetworkEndpoints) => void> = []
    const apply = vi.fn(() => new Promise<NetworkEndpoints>(resolve => finishes.push(resolve)))
    const settings = useNetworkSettings(ipcWith(apply))
    settings.openDohDialog()
    settings.dohChoice.value = 'https://dns.google/dns-query'
    const savingDoh = settings.saveDohEndpoint()

    settings.showDohDialog.value = false
    settings.openDohDialog()
    settings.dohChoice.value = 'https://dns.quad9.net/dns-query'
    finishes[0]({ proxyEndpoint: '', dohEndpoint: 'https://dns.google/dns-query' })
    await savingDoh

    expect(state.networkDohEndpoint).toBe('https://dns.google/dns-query')
    expect(settings.dohChoice.value).toBe('https://dns.quad9.net/dns-query')

    settings.showDohDialog.value = false
    settings.openProxyDialog()
    settings.proxyChoice.value = 'http'
    settings.proxyHost.value = 'proxy.example'
    const savingProxy = settings.saveProxyEndpoint()
    settings.showProxyDialog.value = false
    settings.openProxyDialog()
    settings.proxyChoice.value = 'socks5'
    settings.proxyHost.value = 'other.example'
    settings.proxyPort.value = '1080'
    finishes[1]({ proxyEndpoint: 'http://proxy.example:8080', dohEndpoint: 'https://dns.google/dns-query' })
    await savingProxy

    expect(state.networkProxyEndpoint).toBe('http://proxy.example:8080')
    expect(settings.pendingProxyEndpoint.value).toBe('socks5://other.example:1080')
  })

  it('distinguishes presets, custom resolvers and system DNS', async () => {
    const apply = vi.fn(async (proxyEndpoint: string, dohEndpoint: string) => ({ proxyEndpoint, dohEndpoint }))
    const settings = useNetworkSettings(ipcWith(apply))
    expect(settings.dohSummary.value).toBe('settings.network_system_dns')

    state.networkDohEndpoint = 'https://dns.quad9.net/dns-query'
    settings.openDohDialog()
    expect(settings.dohChoice.value).toBe('https://dns.quad9.net/dns-query')
    expect(settings.dohSummary.value).toBe('Quad9')

    state.networkDohEndpoint = 'https://doh.example.net/abc'
    settings.openDohDialog()
    expect(settings.dohChoice.value).toBe(CUSTOM_DOH)
    expect(settings.dohCustomUrl.value).toBe('https://doh.example.net/abc')
    settings.dohCustomUrl.value = 'http://doh.example.net/abc'
    expect(settings.pendingDohEndpoint.value).toBeNull()

    settings.dohChoice.value = ''
    await settings.saveDohEndpoint()
    expect(apply).toHaveBeenCalledWith('', '')
    expect(state.networkDohEndpoint).toBe('')
    expect(settings.showDohDialog.value).toBe(false)
  })
})
