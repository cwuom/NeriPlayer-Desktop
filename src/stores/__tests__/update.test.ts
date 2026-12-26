import { createPinia, setActivePinia } from 'pinia'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { UpdateCheck } from '@/modules/update/updateModel'
import { useUpdateStore } from '@/stores/update'
import { useGitHubProxyStore } from '@/stores/update/githubProxy'
import { createInvokeRouter, deferred, flushPromises } from './storeTestUtils'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('./storeTestUtils').createInvokeRouter> | null,
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  toasts: [] as Array<{ text: string; action?: { handler: () => void } }>,
  listenError: null as unknown,
  userData: null as unknown,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (event: string, handler: (event: { payload: unknown }) => void) => {
    if (mocks.listenError) throw mocks.listenError
    mocks.listeners.set(event, handler)
    return () => { mocks.listeners.delete(event) }
  },
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))
vi.mock('@/modules/persistence/userData', () => ({ preloadedUserData: () => mocks.userData }))
vi.mock('@/stores/toast', () => ({
  useToastStore: () => ({
    show: (text: string, _type: string, options: { action?: { handler: () => void } }) => {
      mocks.toasts.push({ text, action: options.action })
    },
  }),
}))

function check(overrides: Partial<UpdateCheck> = {}): UpdateCheck {
  return {
    status: 'available',
    currentVersion: '1.0.0',
    latestVersion: '1.1.0',
    releaseUrl: 'https://example.invalid/r',
    inApp: true,
    unsupportedReason: null,
    summary: { downloadBytes: 1000, fullBytes: 9000, changedFiles: 1, totalFiles: 4 },
    ...overrides,
  }
}

/** 假页面，只有可见状态 */
function stubPage() {
  const page = Object.assign(new EventTarget(), { hidden: false })
  vi.stubGlobal('document', page)
  return page
}

describe('update store', () => {
  beforeEach(() => {
    // 每个用例从空存储开始：上一个用例写下的上次检查时间不能影响自动检查
    vi.stubGlobal('localStorage', new MemoryStorage())
    stubPage()
    setActivePinia(createPinia())
    mocks.router = createInvokeRouter()
    mocks.router.on('update_set_proxies', () => undefined)
    mocks.router.on('probe_platform_connectivity', () => true)
    mocks.listeners.clear()
    mocks.toasts = []
    mocks.listenError = null
    mocks.userData = null
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('opens the dialog for a manual check and only toasts for a background one', async () => {
    mocks.router!.on('update_check', () => check())
    const store = useUpdateStore()

    await store.checkForUpdates({ manual: false })
    expect(store.phase).toBe('available')
    expect(store.dialogOpen).toBe(false)
    expect(mocks.toasts.map(toast => toast.text)).toEqual(['update.toast_available'])
    mocks.toasts[0].action!.handler()
    expect(store.dialogOpen).toBe(true)

    store.dialogOpen = false
    await store.checkForUpdates({ manual: true })
    expect(store.dialogOpen).toBe(true)
    expect(store.lastCheckAt).not.toBeNull()
  })

  it('stays silent about a skipped version on background checks', async () => {
    mocks.router!.on('update_check', () => check())
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    store.skipCurrentVersion()
    expect(store.skippedVersion).toBe('1.1.0')
    expect(store.dialogOpen).toBe(false)

    await store.checkForUpdates({ manual: false })
    expect(mocks.toasts).toHaveLength(0)
  })

  it('maps up-to-date and disabled builds to their own phases', async () => {
    mocks.router!.on('update_check', () => check({ status: 'upToDate', latestVersion: null }), () => check({ status: 'disabled' }))
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    expect(store.phase).toBe('upToDate')
    expect(store.dialogOpen).toBe(false)
    await store.checkForUpdates({ manual: true })
    expect(store.phase).toBe('disabled')
  })

  it('reports manual check failures but swallows background ones', async () => {
    mocks.router!.on('update_check', () => { throw { code: 'network', message: 'offline' } })
    mocks.router!.set('probe_platform_connectivity', () => false, () => true)
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: false })
    expect(store.phase).toBe('idle')
    expect(store.errorCode).toBeNull()

    await store.checkForUpdates({ manual: true })
    expect(store.phase).toBe('error')
    expect(store.errorCode).toBe('network')
    expect(store.errorStage).toBe('check')
  })

  it('downloads with progress, then installs', async () => {
    const download = deferred<unknown>()
    mocks.router!.on('update_check', () => check())
    mocks.router!.on('update_download', () => download.promise)
    mocks.router!.on('update_install', () => undefined)
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })

    const running = store.download()
    await flushPromises()
    expect(store.phase).toBe('downloading')
    expect(store.busy).toBe(true)
    mocks.listeners.get('update:progress')!({ payload: { downloaded: 400, total: 1000 } })
    expect(store.progress).toEqual({ downloaded: 400, total: 1000 })

    download.resolve(undefined)
    await running
    expect(store.phase).toBe('ready')
    expect(mocks.listeners.has('update:progress')).toBe(false)

    await store.install()
    expect(store.phase).toBe('installing')
    expect(mocks.router!.callsOf('update_install')).toHaveLength(1)
  })

  it('returns to available when the user cancels, and retries failed downloads', async () => {
    mocks.router!.on('update_check', () => check())
    mocks.router!.on(
      'update_download',
      () => { throw { code: 'cancelled', message: 'cancelled' } },
      () => { throw { code: 'corrupted', message: 'bad hash' } },
      () => undefined,
    )
    mocks.router!.on('update_cancel', () => undefined)
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })

    await store.download()
    expect(store.phase).toBe('available')
    expect(store.errorCode).toBeNull()

    await store.download()
    expect(store.phase).toBe('error')
    expect(store.errorStage).toBe('download')

    void store.retry()
    await flushPromises()
    expect(store.phase).toBe('ready')
  })

  it('does not start a download that was cancelled while it was being prepared', async () => {
    const applied = deferred<unknown>()
    mocks.router!.on('update_check', () => check())
    mocks.router!.on('update_cancel', () => undefined)
    mocks.router!.on('update_download', () => undefined)
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })

    mocks.router!.set('update_set_proxies', () => applied.promise, () => undefined)
    const running = store.download()
    await flushPromises()
    await store.cancelDownload()
    applied.resolve(undefined)
    await running
    expect(store.phase).toBe('available')
    expect(mocks.router!.callsOf('update_download')).toHaveLength(0)

    // 取消只管那一次
    await store.download()
    expect(store.phase).toBe('ready')
  })

  it('checks again before retrying a failed install or download, and goes on if the version is still the same', async () => {
    mocks.router!.on('update_check', () => check())
    mocks.router!.on('update_download', () => undefined, () => { throw { code: 'noUpdate', message: 'check first' } })
    mocks.router!.on('update_install', () => { throw { code: 'permission', message: 'locked' } })
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    await store.download()
    await store.install()
    expect(store.phase).toBe('error')
    expect(store.errorStage).toBe('install')

    // 重试先重新检查；还是同一个版本就接着下载
    void store.retry()
    await flushPromises()
    expect(mocks.router!.callsOf('update_check')).toHaveLength(2)
    expect(mocks.router!.callsOf('update_download')).toHaveLength(2)
    expect(store.errorCode).toBe('noUpdate')

    // 期间出了更新的版本：先给用户看，不直接下载
    mocks.router!.set('update_check', () => check({ latestVersion: '1.2.0' }))
    void store.retry()
    await flushPromises()
    expect(mocks.router!.callsOf('update_download')).toHaveLength(2)
    expect(store.phase).toBe('available')
  })

  it('reports a download error when progress events cannot be subscribed', async () => {
    mocks.router!.on('update_check', () => check({ summary: null }))
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    mocks.listenError = new Error('event bridge unavailable')

    await store.download()
    expect(store.phase).toBe('error')
    expect(store.errorStage).toBe('download')
    expect(store.progress).toEqual({ downloaded: 0, total: 0 })
    expect(mocks.router!.callsOf('update_download')).toHaveLength(0)
  })

  it('does not start a download for builds that cannot update in place', async () => {
    mocks.router!.on('update_check', () => check({ inApp: false, unsupportedReason: 'windowsMsi', summary: null }))
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    await store.download()
    expect(mocks.router!.callsOf('update_download')).toHaveLength(0)
    expect(store.phase).toBe('available')
  })

  it('forwards cancel only while downloading and respects the auto-check switch', async () => {
    mocks.router!.on('update_check', () => check())
    const store = useUpdateStore()
    await store.cancelDownload()
    expect(mocks.router!.callsOf('update_cancel')).toHaveLength(0)

    // 默认关闭，启动时不联网
    expect(store.autoCheck).toBe(false)
    await store.checkOnLaunch()
    expect(mocks.router!.callsOf('update_check')).toHaveLength(0)

    store.setAutoCheck(false)
    await store.checkOnLaunch()
    expect(mocks.router!.callsOf('update_check')).toHaveLength(0)

    store.setAutoCheck(true)
    await store.checkOnLaunch()
    expect(mocks.router!.callsOf('update_check')).toHaveLength(1)
    // 刚检查过，间隔内再次启动不重复请求
    await store.checkOnLaunch()
    expect(mocks.router!.callsOf('update_check')).toHaveLength(1)
  })

  it('hands a downloaded update across a released page so it can still be installed', async () => {
    const store = useUpdateStore()
    expect(store.stagedForTray()).toBeNull()
    store.check = check()
    store.phase = 'ready'
    const staged = store.stagedForTray()
    expect(staged).toEqual(check())

    setActivePinia(createPinia())
    mocks.userData = { trayRestore: { snapshot: { stagedUpdate: staged } } }
    const rebuilt = useUpdateStore()
    expect(rebuilt.phase).toBe('ready')
    expect(rebuilt.check).toEqual(check())
    mocks.router!.on('update_install', () => undefined)
    await rebuilt.install()
    expect(mocks.router!.callsOf('update_install')).toHaveLength(1)
  })
})

describe('update store with a GitHub proxy', () => {
  const blocked = () => { throw { code: 'network', message: 'connect timeout' } }
  const proxiesSent = () => mocks.router!.callsOf('update_set_proxies').map(call => call.args?.proxies)
  const commands = () => mocks.router!.calls.map(call => call.command)

  beforeEach(() => {
    vi.stubGlobal('localStorage', new MemoryStorage())
    stubPage()
    setActivePinia(createPinia())
    mocks.router = createInvokeRouter()
    mocks.router.on('update_set_proxies', () => undefined)
    mocks.router.on('probe_platform_connectivity', () => true)
    mocks.listeners.clear()
    mocks.toasts = []
    mocks.listenError = null
    mocks.userData = null
  })

  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('tells the backend which proxies are allowed before every check and download', async () => {
    mocks.router!.on('update_check', () => check())
    mocks.router!.on('update_download', () => undefined)
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    await store.download()
    expect(commands()).toEqual(['update_set_proxies', 'update_check', 'update_set_proxies', 'update_download'])
    expect(proxiesSent()).toEqual([[], []])
  })

  it('does not check at all when the backend could not be told', async () => {
    mocks.router!.set('update_set_proxies', () => { throw new Error('bridge down') })
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    expect(store.errorCode).toBe('unknown')
    expect(commands()).toEqual(['update_set_proxies'])
  })

  it('asks when GitHub cannot be reached, and checks again through the proxy only after a yes', async () => {
    mocks.router!.on('update_check', blocked, () => check())
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    expect(store.offerProxy).toBe(true)
    expect(store.dialogOpen).toBe(true)
    expect(proxiesSent()).toEqual([[]])

    store.enableProxyAndRetry()
    await flushPromises()
    expect(proxiesSent().at(-1)).toEqual(['https://gh-proxy.com/', 'https://gh-proxy.org/'])
    expect(store.phase).toBe('available')
    expect(store.offerProxy).toBe(false)
  })

  it('does not offer the proxy for other problems, or when it is already on', async () => {
    const store = useUpdateStore()
    for (const code of ['offline', 'proxyUnreachable', 'unavailable', 'rateLimited', 'clock', 'signature', 'diskFull']) {
      mocks.router!.set('update_check', () => { throw { code, message: code } })
      await store.checkForUpdates({ manual: true })
      expect(store.errorCode).toBe(code)
      expect(store.offerProxy, code).toBe(false)
      expect(store.dialogOpen, code).toBe(false)
    }

    // 直连失败的结果回来时，用户已经在设置里开了代理
    mocks.router!.set('update_check', blocked)
    useGitHubProxyStore().setEnabled(true)
    await store.checkForUpdates({ manual: true })
    expect(store.phase).toBe('error')
    expect(store.offerProxy).toBe(false)
  })

  it('offers the proxy for a blocked download and then picks up the same download', async () => {
    mocks.router!.on('update_check', () => check())
    const second = deferred<unknown>()
    mocks.router!.on('update_download', blocked, () => second.promise, () => undefined)
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    // 窗口开着：直接在窗口里问，不再另外通知
    await store.download()
    expect(store.offerProxy).toBe(true)
    expect(mocks.toasts).toHaveLength(0)

    // 下载途中关掉了窗口：发一条可点的通知
    void store.retry()
    await flushPromises()
    store.dialogOpen = false
    second.reject({ code: 'network', message: 'connect timeout' })
    await flushPromises()
    expect(store.dialogOpen).toBe(false)
    expect(mocks.toasts.map(toast => toast.text)).toEqual(['update.toast_blocked'])
    mocks.toasts[0].action!.handler()
    expect(store.dialogOpen).toBe(true)

    // 先检查再下载，两步都要等完
    store.enableProxyAndRetry()
    await flushPromises(60)
    expect(store.phase).toBe('ready')
  })

  it('blames the connection, not GitHub or the proxy, when nothing else can be reached', async () => {
    mocks.router!.set('probe_platform_connectivity', () => false)
    mocks.router!.on('update_check', blocked, () => { throw { code: 'proxyUnreachable', message: '' } }, () => check())
    mocks.router!.on('update_download', blocked)
    const store = useUpdateStore()
    const outcome = () => [store.errorStage, store.errorCode, store.offerProxy]
    await store.checkForUpdates({ manual: true })
    expect(outcome()).toEqual(['check', 'offline', false])
    await store.checkForUpdates({ manual: true })
    expect(outcome()).toEqual(['check', 'offline', false])
    await store.checkForUpdates({ manual: true })
    await store.download()
    expect(outcome()).toEqual(['download', 'offline', false])
    expect(mocks.toasts).toHaveLength(0)
  })

  it('does not wait forever to find out whether other sites can be reached', async () => {
    vi.useFakeTimers()
    try {
      mocks.router!.set('probe_platform_connectivity', () => new Promise(() => {}))
      mocks.router!.on('update_check', blocked)
      const store = useUpdateStore()
      const running = store.checkForUpdates({ manual: true })
      await vi.advanceTimersByTimeAsync(14_000)
      expect(store.phase).toBe('checking')
      await vi.advanceTimersByTimeAsync(2_000)
      await running
      expect(store.errorCode).toBe('offline')
    } finally {
      vi.useRealTimers()
    }
  })

  it('goes back to where it was when turning the proxy off stops the work', async () => {
    const cancelled = () => { throw { code: 'cancelled', message: 'cancelled' } }
    mocks.router!.on('update_check', cancelled, () => check())
    mocks.router!.on('update_download', cancelled)
    const store = useUpdateStore()
    store.openDialog()
    await store.checkForUpdates({ manual: true })
    expect(store.phase).toBe('idle')
    expect(store.dialogOpen).toBe(false)
    expect(store.errorCode).toBeNull()

    await store.checkForUpdates({ manual: true })
    await store.download()
    expect(store.phase).toBe('available')
  })

  it('stops waiting for other sites when a failed download is cancelled', async () => {
    mocks.router!.set('probe_platform_connectivity', () => new Promise(() => {}))
    mocks.router!.on('update_check', () => check())
    mocks.router!.on('update_download', blocked)
    mocks.router!.on('update_cancel', () => undefined)
    const store = useUpdateStore()
    await store.checkForUpdates({ manual: true })
    const running = store.download()
    await flushPromises()
    expect(store.phase).toBe('downloading')
    await store.cancelDownload()
    await running
    expect(store.phase).toBe('available')
  })

  describe('on launch', () => {
    async function launch() {
      const store = useUpdateStore()
      void store.checkForUpdates({ manual: false })
      await flushPromises()
      return store
    }

    it('mentions a blocked GitHub once, when other sites can be reached', async () => {
      mocks.router!.on('update_check', blocked)
      const store = await launch()
      expect(mocks.toasts.map(toast => toast.text)).toEqual(['update.toast_blocked'])
      expect(store.dialogOpen).toBe(false)
      expect(store.offerProxy).toBe(true)

      setActivePinia(createPinia())
      expect((await launch()).phase).toBe('idle')
      expect(mocks.toasts).toHaveLength(1)
      expect(mocks.router!.callsOf('probe_platform_connectivity')).toHaveLength(1)
    })

    it('stays silent when nothing else can be reached either', async () => {
      mocks.router!.on('update_check', blocked)
      mocks.router!.set('probe_platform_connectivity', () => false, () => { throw new Error('probe failed') })
      expect((await launch()).phase).toBe('idle')
      expect((await launch()).phase).toBe('idle')
      expect(mocks.toasts).toHaveLength(0)
    })

    it('stays silent about other failures and when the proxy is already on', async () => {
      mocks.router!.on('update_check', () => { throw { code: 'offline', message: 'offline' } }, blocked)
      expect((await launch()).phase).toBe('idle')
      useGitHubProxyStore().setEnabled(true)
      expect((await launch()).phase).toBe('idle')
      expect(mocks.router!.callsOf('probe_platform_connectivity')).toHaveLength(0)
      expect(mocks.toasts).toHaveLength(0)
    })

    it('stays silent when the user turns the proxy on while other sites are being tried', async () => {
      const probe = deferred<boolean>()
      mocks.router!.on('update_check', blocked)
      mocks.router!.set('probe_platform_connectivity', () => probe.promise)
      const store = await launch()
      expect(store.phase).toBe('checking')
      useGitHubProxyStore().setEnabled(true)
      probe.resolve(true)
      await flushPromises()
      expect(store.phase).toBe('idle')
      expect(mocks.toasts).toHaveLength(0)
    })

    it('waits with the one reminder until the window can be seen', async () => {
      const page = stubPage()
      page.hidden = true
      mocks.router!.on('update_check', blocked)
      await launch()
      page.dispatchEvent(new Event('visibilitychange'))
      expect(mocks.toasts).toHaveLength(0)

      page.hidden = false
      page.dispatchEvent(new Event('visibilitychange'))
      page.dispatchEvent(new Event('visibilitychange'))
      expect(mocks.toasts.map(toast => toast.text)).toEqual(['update.toast_blocked'])
    })

    it('leaves the result of a check alone that the user made first', async () => {
      mocks.router!.on('update_check', blocked)
      const store = useUpdateStore()
      store.setAutoCheck(true)
      await store.checkForUpdates({ manual: true })
      await store.checkOnLaunch()
      expect(store.phase).toBe('error')
      expect(store.dialogOpen).toBe(true)
      expect(mocks.router!.callsOf('update_check')).toHaveLength(1)
    })
  })
})
