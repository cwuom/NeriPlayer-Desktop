// @vitest-environment happy-dom
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  AUTH_CHANGED_EVENT, useAuthStore, type AuthStatusResponse, type BackendAuthInfo, type YoutubeSessionStatus,
} from '@/stores/auth'
import { createInvokeRouter, deferred, flushPromises } from './storeTestUtils'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('./storeTestUtils').createInvokeRouter> | null,
  profileHandler: null as ((event: { payload: string }) => Promise<void>) | null,
  toasts: [] as string[],
  invalidated: [] as string[],
  resolverCleared: 0,
  prefetchCleared: 0,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: async (_event: string, handler: (event: { payload: string }) => Promise<void>) => {
    mocks.profileHandler = handler
    return () => { mocks.profileHandler = null }
  },
}))
vi.mock('@/i18n', () => ({
  default: {
    global: {
      t: (key: string, params?: Record<string, unknown>) => (params ? `${key}|${JSON.stringify(params)}` : key),
    },
  },
}))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))
vi.mock('@/stores/toast', () => ({
  useToastStore: () => ({
    show: (text: string, type = 'info') => { mocks.toasts.push(`${type}:${text}`) },
    success: (text: string) => { mocks.toasts.push(`success:${text}`) },
    error: (text: string) => { mocks.toasts.push(`error:${text}`) },
  }),
}))
vi.mock('@/stores/recommend', () => ({
  useRecommendStore: () => ({ invalidatePlatform: (platform: string) => { mocks.invalidated.push(platform) } }),
}))
vi.mock('@/modules/playback/playbackSource', () => ({
  playbackUrlResolver: { clear: () => { mocks.resolverCleared++ } },
}))
vi.mock('@/modules/playback/playbackPrefetch', () => ({
  playbackPrefetchManager: { clear: () => { mocks.prefetchCleared++ } },
}))

function info(platform: string, nickname: string | null, avatar: string | null = `https://img/${platform}.png`): BackendAuthInfo {
  return { platform, logged_in: true, account_id: platform === 'youtube' ? null : `${platform}-id`, nickname, avatar_url: avatar }
}

function loggedOutInfo(platform: string): BackendAuthInfo {
  return { platform, logged_in: false, account_id: null, nickname: null, avatar_url: null }
}

function status(overrides: Partial<AuthStatusResponse> = {}): AuthStatusResponse {
  return {
    netease: loggedOutInfo('netease'),
    bilibili: loggedOutInfo('bilibili'),
    youtube: loggedOutInfo('youtube'),
    ...overrides,
  }
}

const loggedOut = { loggedIn: false, accountId: null, nickname: null, avatarUrl: null }

describe('auth store', () => {
  let router: ReturnType<typeof createInvokeRouter>
  let authEvents: string[]
  let accountChanges: boolean[]
  const recordAuthEvent = (event: Event) => {
    const detail = (event as CustomEvent<{ platform: string; accountChanged: boolean }>).detail
    authEvents.push(String(detail.platform))
    accountChanges.push(detail.accountChanged)
  }

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    mocks.profileHandler = null
    mocks.toasts = []
    mocks.invalidated = []
    mocks.resolverCleared = 0
    mocks.prefetchCleared = 0
    authEvents = []
    accountChanges = []
    window.addEventListener(AUTH_CHANGED_EVENT, recordAuthEvent)
    setActivePinia(createPinia())
  })

  afterEach(() => {
    window.removeEventListener(AUTH_CHANGED_EVENT, recordAuthEvent)
  })

  describe('checkStatus', () => {
    it('maps the snake_case backend summary for every platform', async () => {
      router.on('check_auth_status', () => status({
        netease: info('netease', 'neo'),
        youtube: info('youtube', 'yt'),
      }))
      const auth = useAuthStore()
      expect(auth.statusChecked).toBe(false)

      await auth.checkStatus()

      expect(auth.netease).toEqual({ loggedIn: true, accountId: 'netease-id', nickname: 'neo', avatarUrl: 'https://img/netease.png' })
      expect(auth.bilibili).toEqual(loggedOut)
      expect(auth.youtube).toEqual({ loggedIn: true, accountId: null, nickname: 'yt', avatarUrl: 'https://img/youtube.png' })
      expect(auth.isAnyLoggedIn).toBe(true)
      expect(auth.statusChecked).toBe(true)
      // 资料完整时不额外刷新 YouTube 资料
      expect(router.callsOf('refresh_youtube_profile')).toHaveLength(0)
    })

    it('drops a status response that arrives after a newer check', async () => {
      const stale = deferred<AuthStatusResponse>()
      router.on('check_auth_status', () => stale.promise, () => status({ netease: info('netease', 'new account') }))
      const auth = useAuthStore()

      const first = auth.checkStatus()
      const second = auth.checkStatus()
      await second
      stale.resolve(status({ netease: info('netease', 'old account') }))
      await first

      expect(auth.netease.nickname).toBe('new account')
    })

    it('keeps the same account object when nothing changed so pages do not reload', async () => {
      router.on('check_auth_status', () => status({ netease: info('netease', 'neo') }))
      const auth = useAuthStore()
      await auth.checkStatus()
      const before = auth.netease

      await auth.checkStatus()

      expect(auth.netease).toBe(before)
    })

    it('tells apart accounts that share a nickname and avatar', async () => {
      const first = info('netease', 'neo')
      router.on('check_auth_status', () => status({ netease: first }), () => status({ netease: { ...first, account_id: 'other' } }))
      const auth = useAuthStore()
      await auth.checkStatus()

      await auth.checkStatus()

      expect(auth.netease.accountId).toBe('other')
    })

    it('marks the check as finished even when the backend fails', async () => {
      router.on('check_auth_status', () => { throw new Error('bridge down') }, () => status())
      const auth = useAuthStore()

      await expect(auth.checkStatus()).resolves.toBeUndefined()

      expect(auth.statusChecked).toBe(true)
      expect(auth.netease).toEqual(loggedOut)
      // 查完了但没有结论，不能当成已退出；之后查成功才算确认
      expect(auth.statusConfirmed).toBe(false)
      await auth.checkStatus()
      expect(auth.statusConfirmed).toBe(true)
    })

    it('supersedes a pending login of an invalidated platform', async () => {
      const login = deferred<BackendAuthInfo>()
      router.on('login_bilibili', () => login.promise)
      router.on('check_auth_status', () => status())
      const auth = useAuthStore()

      const pendingLogin = auth.loginBilibili()
      expect(auth.loggingIn).toBe('bilibili')
      await auth.checkStatus({ invalidatePending: ['bilibili', 'not-a-platform'] })
      expect(auth.loggingIn).toBeNull()

      login.resolve(info('bilibili', 'late'))
      await pendingLogin

      expect(auth.bilibili).toEqual(loggedOut)
      expect(mocks.toasts).toEqual([])
    })

    it('reloads status and notifies pages when the backend reports a profile update', async () => {
      router.on('check_auth_status', () => status({ netease: info('netease', 'neo') }))
      const auth = useAuthStore()
      await auth.checkStatus()
      expect(mocks.profileHandler).not.toBeNull()

      await mocks.profileHandler!({ payload: 'unknown' })
      expect(router.callsOf('check_auth_status')).toHaveLength(1)

      await mocks.profileHandler!({ payload: 'netease' })
      expect(router.callsOf('check_auth_status')).toHaveLength(2)
      expect(authEvents).toEqual(['netease'])
      expect(accountChanges).toEqual([false])
      expect(mocks.invalidated).toEqual(['netease'])
    })
  })

  describe('YouTube profile completion', () => {
    it('asks the backend for missing profile fields only once per session', async () => {
      router.on('check_auth_status', () => status({ youtube: info('youtube', null, null) }))
      router.on('refresh_youtube_profile', () => info('youtube', null, null))
      const auth = useAuthStore()

      await auth.checkStatus()
      await flushPromises()
      await auth.checkStatus()
      await flushPromises()

      expect(router.callsOf('refresh_youtube_profile')).toHaveLength(1)
      expect(auth.youtube).toEqual({ loggedIn: true, accountId: null, nickname: null, avatarUrl: null })
    })

    it('applies a completed profile but ignores a logged-out refresh result', async () => {
      router.on('check_auth_status', () => status({ youtube: info('youtube', null) }))
      router.on('refresh_youtube_profile', () => loggedOutInfo('youtube'))
      const auth = useAuthStore()
      await auth.checkStatus()
      await flushPromises()
      expect(auth.youtube.loggedIn).toBe(true)

      // 重新登录后允许再补一次资料
      router.on('login_youtube', () => info('youtube', null))
      router.set('refresh_youtube_profile', () => info('youtube', 'Filled', 'https://img/filled.png'))
      await auth.loginYoutube()
      await flushPromises()

      expect(auth.youtube).toEqual({ loggedIn: true, accountId: null, nickname: 'Filled', avatarUrl: 'https://img/filled.png' })
      expect(router.callsOf('refresh_youtube_profile')).toHaveLength(2)
    })
  })

  describe('YouTube account verification', () => {
    const expired: YoutubeSessionStatus = { sessionExpired: true, renewal: 'failed', checkedAtMs: 1_700_000_000_000 }

    async function loggedInStore() {
      router.on('check_auth_status', () => status({ youtube: info('youtube', 'Old name') }))
      const auth = useAuthStore()
      await auth.checkStatus()
      return auth
    }

    it('rereads the profile and then the session status', async () => {
      const auth = await loggedInStore()
      router.on('refresh_youtube_profile', () => info('youtube', 'New name'))
      router.on('get_youtube_session_status', () => expired)

      await expect(auth.verifyYoutubeAccount()).resolves.toBe(true)

      expect(router.calls.map(call => call.command).slice(-2)).toEqual(['refresh_youtube_profile', 'get_youtube_session_status'])
      expect(auth.youtube.nickname).toBe('New name')
      expect(auth.youtubeSession).toEqual(expired)
    })

    it('still reads the session status when the profile could not be read', async () => {
      const auth = await loggedInStore()
      router.on('refresh_youtube_profile', () => { throw 'proxy reset' })
      router.on('get_youtube_session_status', () => ({ sessionExpired: false, renewal: 'waiting', checkedAtMs: null }))

      await expect(auth.verifyYoutubeAccount()).resolves.toBe(false)

      expect(auth.youtube.nickname).toBe('Old name')
      expect(auth.youtubeSession?.renewal).toBe('waiting')
    })

    it('does nothing while signed out', async () => {
      const auth = useAuthStore()

      await expect(auth.verifyYoutubeAccount()).resolves.toBe(false)

      expect(router.calls).toEqual([])
      expect(auth.youtubeSession).toBeNull()
    })

    it('shares one profile request with the missing-profile completion', async () => {
      const profile = deferred<BackendAuthInfo>()
      router.on('check_auth_status', () => status({ youtube: info('youtube', null, null) }))
      router.on('refresh_youtube_profile', () => profile.promise)
      router.on('get_youtube_session_status', () => expired)
      const auth = useAuthStore()

      await auth.checkStatus()
      const verifying = auth.verifyYoutubeAccount()
      profile.resolve(info('youtube', 'Filled'))
      await verifying
      await flushPromises()

      expect(router.callsOf('refresh_youtube_profile')).toHaveLength(1)
      expect(auth.youtube.nickname).toBe('Filled')
    })

    it('drops the old session status when the account changes', async () => {
      const auth = await loggedInStore()
      const late = deferred<YoutubeSessionStatus>()
      router.on('refresh_youtube_profile', () => info('youtube', 'Old name'))
      router.on('get_youtube_session_status', () => expired, () => late.promise)
      router.on('logout', () => undefined)
      await auth.verifyYoutubeAccount()
      expect(auth.youtubeSession).toEqual(expired)

      const verifying = auth.verifyYoutubeAccount()
      await flushPromises()
      await auth.logout('youtube')
      expect(auth.youtubeSession).toBeNull()
      late.resolve(expired)
      await verifying

      expect(auth.youtubeSession).toBeNull()
    })

    it('fills the new account profile after the shared request for the old one is dropped', async () => {
      const auth = await loggedInStore()
      const stale = deferred<BackendAuthInfo>()
      router.on('refresh_youtube_profile', () => stale.promise, () => info('youtube', 'B name', 'https://img/b.png'))
      router.on('get_youtube_session_status', () => expired)
      router.on('login_with_cookies', () => info('youtube', null, null))

      const verifying = auth.verifyYoutubeAccount()
      await flushPromises()
      // 资料不全的 B 登录时，A 的核验还在路上，B 的补全被同一个请求挡住
      await auth.loginWithCookies('youtube', 'SID=b')
      expect(router.callsOf('refresh_youtube_profile')).toHaveLength(1)

      stale.resolve(info('youtube', 'A name'))
      await verifying
      await flushPromises()

      expect(router.callsOf('refresh_youtube_profile')).toHaveLength(2)
      expect(auth.youtube.nickname).toBe('B name')
    })

    it('forgets the old verdict when a config import replaces the YouTube account', async () => {
      const auth = await loggedInStore()
      router.on('refresh_youtube_profile', () => info('youtube', 'Old name'))
      router.on('get_youtube_session_status', () => expired)
      await auth.verifyYoutubeAccount()
      expect(auth.youtubeSession).toEqual(expired)

      // 只换了别的平台时保留
      router.set('check_auth_status', () => status({ youtube: info('youtube', 'Old name') }))
      await auth.checkStatus({ invalidatePending: ['bilibili'] })
      expect(auth.youtubeSession).toEqual(expired)

      router.set('check_auth_status', () => status({ youtube: info('youtube', 'Imported') }))
      await auth.checkStatus({ invalidatePending: ['youtube'] })
      expect(auth.youtubeSession).toBeNull()
      expect(auth.youtube.nickname).toBe('Imported')
    })
  })

  describe('login and logout', () => {
    it('stores the account, clears caches and broadcasts the change on success', async () => {
      router.on('login_netease', () => info('netease', 'neo'))
      const auth = useAuthStore()

      await auth.loginNetease()

      expect(auth.netease).toEqual({ loggedIn: true, accountId: 'netease-id', nickname: 'neo', avatarUrl: 'https://img/netease.png' })
      expect(auth.loggingIn).toBeNull()
      expect(authEvents).toEqual(['netease'])
      expect(accountChanges).toEqual([true])
      expect(mocks.invalidated).toEqual(['netease'])
      expect(mocks.resolverCleared).toBe(1)
      expect(mocks.prefetchCleared).toBe(1)
      expect(mocks.toasts).toEqual(['success:settings.login_success|{"platform":"settings.netease_account"}'])
    })

    it('discards a login that finishes after the user logged out', async () => {
      const login = deferred<BackendAuthInfo>()
      router.on('login_netease', () => login.promise)
      router.on('logout', () => undefined)
      const auth = useAuthStore()

      const pendingLogin = auth.loginNetease()
      await auth.logout('netease')
      expect(auth.loggingIn).toBeNull()
      login.resolve(info('netease', 'too late'))
      await pendingLogin

      expect(auth.netease).toEqual(loggedOut)
      expect(mocks.toasts).toEqual(['success:settings.logout_success|{"platform":"settings.netease_account"}'])
    })

    it('reports a cancelled login as info and other failures as errors', async () => {
      router.on('login_bilibili',
        () => { throw 'user cancelled the window' },
        () => { throw 'network error' },
        () => { throw 'Authentication superseded' })
      const auth = useAuthStore()

      await auth.loginBilibili()
      await auth.loginBilibili()
      await auth.loginBilibili()

      expect(mocks.toasts).toEqual([
        'info:settings.login_cancelled',
        'error:settings.login_failed|{"platform":"settings.bilibili_account"}',
      ])
      expect(auth.loggingIn).toBeNull()
      expect(auth.bilibili).toEqual(loggedOut)
    })

    it('keeps the account when logout fails', async () => {
      router.on('login_youtube', () => info('youtube', 'yt'))
      router.on('logout', () => { throw new Error('keychain locked') })
      const auth = useAuthStore()
      await auth.loginYoutube()
      mocks.toasts = []

      await auth.logout('youtube')
      await auth.logout('not-a-platform')

      expect(auth.youtube.loggedIn).toBe(true)
      expect(mocks.toasts).toEqual([])
      expect(router.callsOf('logout')).toHaveLength(1)
    })
  })

  describe('loginWithCookies', () => {
    it('rejects unknown platforms without calling the backend', async () => {
      const auth = useAuthStore()

      await expect(auth.loginWithCookies('spotify', 'a=b')).resolves.toBe(false)

      expect(router.calls).toEqual([])
    })

    it('returns false and keeps state when the cookies do not log in', async () => {
      router.on('login_with_cookies', () => loggedOutInfo('netease'))
      const auth = useAuthStore()

      await expect(auth.loginWithCookies('netease', 'MUSIC_U=expired')).resolves.toBe(false)

      expect(auth.netease).toEqual(loggedOut)
      expect(authEvents).toEqual([])
      expect(router.callsOf('login_with_cookies')[0].args).toEqual({ platform: 'netease', rawCookies: 'MUSIC_U=expired' })
    })

    it('shows the backend error and returns false on failure', async () => {
      router.on('login_with_cookies', () => { throw 'COOKIE_INVALID' })
      const auth = useAuthStore()

      await expect(auth.loginWithCookies('bilibili', 'SESSDATA=x')).resolves.toBe(false)

      expect(mocks.toasts).toEqual(['error:COOKIE_INVALID'])
      expect(auth.loggingIn).toBeNull()
    })

    it('logs in and broadcasts on success', async () => {
      router.on('login_with_cookies', () => info('bilibili', 'up'))
      const auth = useAuthStore()

      await expect(auth.loginWithCookies('bilibili', 'SESSDATA=ok')).resolves.toBe(true)

      expect(auth.bilibili).toEqual({ loggedIn: true, accountId: 'bilibili-id', nickname: 'up', avatarUrl: 'https://img/bilibili.png' })
      expect(authEvents).toEqual(['bilibili'])
    })
  })
})
