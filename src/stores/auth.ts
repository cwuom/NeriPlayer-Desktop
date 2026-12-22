import { defineStore } from 'pinia'
import { ref, computed, onScopeDispose } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { useToastStore } from './toast'
import { useRecommendStore } from './recommend'
import i18n from '@/i18n'
import { createLogger } from '@/utils/logger'
import { playbackUrlResolver } from '@/modules/playback/playbackSource'
import { playbackPrefetchManager } from '@/modules/playback/playbackPrefetch'

/// 登录态变化事件：库页等已挂载页面据此重新拉取平台数据
export const AUTH_CHANGED_EVENT = 'neri:auth-changed'

export interface AuthChangedDetail {
  platform: string
  accountChanged: boolean
}

const log = createLogger('auth')

export interface PlatformAuth {
  loggedIn: boolean
  /** 平台的账号 ID（网易云用户 ID、B 站 mid）；YouTube 没有，刚登录还没取到资料时也为 null */
  accountId: string | null
  nickname: string | null
  avatarUrl: string | null
}

/** 登录 / 资料刷新命令返回的 AuthInfo（neri_platform::auth::state，serde 默认 snake_case） */
export interface BackendAuthInfo {
  platform: string
  logged_in: boolean
  account_id?: string | null
  nickname: string | null
  avatar_url: string | null
}

/** get_youtube_session_status 的返回：平台确认的登录失效标记与后台续期状态 */
export interface YoutubeSessionStatus {
  sessionExpired: boolean
  renewal: 'incomplete' | 'waiting' | 'checked' | 'failed'
  checkedAtMs: number | null
}

/** check_auth_status 的返回：三平台登录摘要 */
export interface AuthStatusResponse {
  netease: BackendAuthInfo
  bilibili: BackendAuthInfo
  youtube: BackendAuthInfo
}

const emptyAuth = (): PlatformAuth => ({ loggedIn: false, accountId: null, nickname: null, avatarUrl: null })
type AuthPlatform = 'netease' | 'bilibili' | 'youtube'

function isAuthPlatform(platform: string): platform is AuthPlatform {
  return platform === 'netease' || platform === 'bilibili' || platform === 'youtube'
}

function sameAuth(a: PlatformAuth, b: PlatformAuth): boolean {
  return a.loggedIn === b.loggedIn && a.accountId === b.accountId && a.nickname === b.nickname && a.avatarUrl === b.avatarUrl
}

/** 后端 snake_case -> 前端 camelCase */
function mapAuth(raw: BackendAuthInfo | null | undefined): PlatformAuth {
  return {
    loggedIn: raw?.logged_in ?? false,
    accountId: raw?.account_id ?? null,
    nickname: raw?.nickname ?? null,
    avatarUrl: raw?.avatar_url ?? null,
  }
}

export const useAuthStore = defineStore('auth', () => {
  const netease = ref<PlatformAuth>(emptyAuth())
  const bilibili = ref<PlatformAuth>(emptyAuth())
  const youtube = ref<PlatformAuth>(emptyAuth())

  // 正在登录的平台（用于 loading 状态）
  const loggingIn = ref<string | null>(null)
  // 启动时的登录态检查是否已经返回（无论成败）；返回前各平台 loggedIn 都还是默认的 false
  const statusChecked = ref(false)
  // 后端至少成功给过一次登录态；检查失败时仍为 false，此时的 loggedIn 不能当成已退出
  const statusConfirmed = ref(false)
  const youtubeProfileRefreshAttempted = ref(false)
  const youtubeProfileRefreshing = ref(false)
  const youtubeSession = ref<YoutubeSessionStatus | null>(null)
  let youtubeProfileRequest: Promise<boolean> | null = null
  const authRevisions: Record<AuthPlatform, number> = { netease: 0, bilibili: 0, youtube: 0 }
  let loginSequence = 0
  let statusSequence = 0
  let profileListener: Promise<void> | null = null
  let unlistenProfile: UnlistenFn | null = null
  let disposed = false

  function ensureProfileListener() {
    if (!profileListener) {
      profileListener = listen<string>('auth-profile-updated', async event => {
        if (disposed || !isAuthPlatform(event.payload)) return
        await checkStatus()
        // 补齐的是账号 ID 和资料，需要账号 ID 的曲库要重拉一次；账号本身没换
        if (!disposed) notifyAuthChanged(event.payload, { accountChanged: false })
      }).then(unlisten => {
        if (disposed) unlisten()
        else unlistenProfile = unlisten
      }).catch(error => {
        profileListener = null
        log.warn('Failed to listen for account profile updates:', error)
      })
    }
    return profileListener
  }

  onScopeDispose(() => {
    disposed = true
    unlistenProfile?.()
  })

  const isAnyLoggedIn = computed(() =>
    netease.value.loggedIn || bilibili.value.loggedIn || youtube.value.loggedIn
  )

  /** 导入等操作换掉了这些平台的账号：作废在途的登录和旧账号的结论 */
  function invalidatePendingPlatforms(platforms: readonly string[]) {
    for (const platform of platforms) {
      if (!isAuthPlatform(platform)) continue
      authRevisions[platform]++
      // 旧账号的失效核验结论不能挂到新账号上
      if (platform === 'youtube') youtubeSession.value = null
      if (loggingIn.value === platform) {
        loginSequence++
        loggingIn.value = null
      }
    }
  }

  function applyAuthStatus(status: AuthStatusResponse, revisions: Record<AuthPlatform, number>) {
    // 账号没变就保留原对象：页面按对象身份判断换号，设置页、同步后的例行检查不能让首页整页重载
    for (const [platform, target, raw] of [['netease', netease, status.netease], ['bilibili', bilibili, status.bilibili], ['youtube', youtube, status.youtube]] as const) {
      if (revisions[platform] !== authRevisions[platform]) continue
      const next = mapAuth(raw)
      if (!sameAuth(target.value, next)) target.value = next
    }
    if (needsYoutubeProfileRefresh(youtube.value)) {
      void refreshYoutubeProfile()
    }
  }

  /** 启动时检查所有平台登录状态 */
  async function checkStatus(options: { invalidatePending?: readonly string[] } = {}) {
    invalidatePendingPlatforms(options.invalidatePending ?? [])
    const request = ++statusSequence
    const revisions = { ...authRevisions }
    try {
      await ensureProfileListener()
      const status = await invoke<AuthStatusResponse>('check_auth_status')
      if (request !== statusSequence || disposed) return
      applyAuthStatus(status, revisions)
      statusConfirmed.value = true
    } catch (e) {
      log.error('Failed to check auth status:', e)
    } finally {
      statusChecked.value = true
    }
  }

  function needsYoutubeProfileRefresh(value: PlatformAuth) {
    return value.loggedIn && (!value.nickname || !value.avatarUrl)
  }

  async function refreshYoutubeProfile() {
    if (
      youtubeProfileRefreshing.value ||
      youtubeProfileRefreshAttempted.value ||
      !needsYoutubeProfileRefresh(youtube.value)
    ) return

    youtubeProfileRefreshAttempted.value = true
    await requestYoutubeProfile()
  }

  /** 后端重读资料（失败按 2s、5s 重试，连续两次游客页才判失效）；同时只发一次，返回是否得到了结论 */
  function requestYoutubeProfile(): Promise<boolean> {
    youtubeProfileRequest ??= sharedYoutubeProfileRequest()
    return youtubeProfileRequest
  }

  async function sharedYoutubeProfileRequest(): Promise<boolean> {
    const revision = authRevisions.youtube
    try {
      return await loadYoutubeProfile()
    } finally {
      youtubeProfileRefreshing.value = false
      youtubeProfileRequest = null
      // 请求期间换了号：旧账号的结果已丢弃，期间被这次请求挡住的新账号补全要在这里补发
      if (revision !== authRevisions.youtube && needsYoutubeProfileRefresh(youtube.value)) {
        youtubeProfileRefreshAttempted.value = false
        void refreshYoutubeProfile()
      }
    }
  }

  async function loadYoutubeProfile(): Promise<boolean> {
    youtubeProfileRefreshing.value = true
    const revision = authRevisions.youtube
    try {
      const info = await invoke<BackendAuthInfo>('refresh_youtube_profile')
      if (revision !== authRevisions.youtube) return false
      const mapped = mapAuth(info)
      if (mapped.loggedIn && !sameAuth(youtube.value, mapped)) {
        youtube.value = mapped
      }
      return true
    } catch (e) {
      log.warn('Failed to refresh YouTube profile:', e)
      return false
    }
  }

  /** 读取登录失效标记与后台续期状态，后端不发网络请求 */
  async function loadYoutubeSessionStatus() {
    const revision = authRevisions.youtube
    try {
      const status = await invoke<YoutubeSessionStatus | null>('get_youtube_session_status')
      if (revision === authRevisions.youtube) youtubeSession.value = status
    } catch (e) {
      log.warn('Failed to read YouTube session status:', e)
    }
  }

  /**
   * 设置页展示账号时核对 YouTube 登录：重读资料让平台判定会话是否仍有效，再取失效标记和续期状态
   * （对齐 Android 账号卡按账号会话读取资料）。返回是否得到了结论，读取失败时调用方可下次再试
   */
  async function verifyYoutubeAccount(): Promise<boolean> {
    if (!youtube.value.loggedIn) {
      youtubeSession.value = null
      return false
    }
    const settled = await requestYoutubeProfile()
    await loadYoutubeSessionStatus()
    return settled
  }

  const { t } = i18n.global

  // 平台 key -> 显示名映射
  const platformLabel = (key: string) => {
    const map: Record<string, string> = {
      netease: t('settings.netease_account'),
      bilibili: t('settings.bilibili_account'),
      youtube: t('settings.youtube_account'),
    }
    return map[key] ?? key
  }

  /// 登录态变化：作废该平台缓存并广播，让已挂载的页面立刻重拉
  ///
  /// 不广播的话，库页在 onMounted 时才判断是否需要拉数据，
  /// 用户在设置页登录完切回去看到的仍然是空列表。
  /// accountChanged 为 false 表示账号没换（补齐资料、导入不含账号的配置），
  /// 跟着账号走的进行中状态（如听歌计时）不必作废
  function notifyAuthChanged(platform: string, options: { accountChanged?: boolean } = {}) {
    playbackUrlResolver.clear()
    playbackPrefetchManager.clear()
    useRecommendStore().invalidatePlatform(platform)
    const detail: AuthChangedDetail = { platform, accountChanged: options.accountChanged ?? true }
    window.dispatchEvent(new CustomEvent(AUTH_CHANGED_EVENT, { detail }))
    if (platform === 'youtube' && needsYoutubeProfileRefresh(youtube.value)) {
      youtubeProfileRefreshAttempted.value = false
      void refreshYoutubeProfile()
    }
  }

  /** 通用登录流程 */
  async function doLogin(
    key: AuthPlatform,
    command: string,
    target: typeof netease,
  ) {
    const toast = useToastStore()
    const revision = ++authRevisions[key]
    const request = ++loginSequence
    loggingIn.value = key
    try {
      const info = await invoke<BackendAuthInfo>(command)
      if (revision !== authRevisions[key]) return
      const mapped = mapAuth(info)
      authRevisions[key]++
      target.value = mapped
      if (key === 'youtube') {
        youtubeSession.value = null
        youtubeProfileRefreshAttempted.value = false
        if (needsYoutubeProfileRefresh(mapped)) void refreshYoutubeProfile()
      }
      if (mapped.loggedIn) {
        notifyAuthChanged(key)
        toast.success(t('settings.login_success', { platform: platformLabel(key) }))
      }
    } catch (e) {
      if (revision !== authRevisions[key] || String(e).includes('Authentication superseded')) return
      const msg = String(e)
      if (msg.includes('cancelled') || msg.includes('cancel')) {
        toast.show(t('settings.login_cancelled'), 'info')
      } else {
        toast.error(t('settings.login_failed', { platform: platformLabel(key) }))
      }
      log.error(`${key} login failed:`, e)
    } finally {
      if (request === loginSequence) loggingIn.value = null
    }
  }

  /** 网易云登录 */
  async function loginNetease() {
    await doLogin('netease', 'login_netease', netease)
  }

  /** B站登录 */
  async function loginBilibili() {
    await doLogin('bilibili', 'login_bilibili', bilibili)
  }

  /** YouTube Music 登录 */
  async function loginYoutube() {
    await doLogin('youtube', 'login_youtube', youtube)
  }

  /** 登出指定平台 */
  async function logout(platform: string) {
    if (!isAuthPlatform(platform)) return
    const revision = ++authRevisions[platform]
    if (loggingIn.value === platform) {
      loginSequence++
      loggingIn.value = null
    }
    const toast = useToastStore()
    try {
      await invoke('logout', { platform })
      if (revision !== authRevisions[platform]) return
      authRevisions[platform]++
      switch (platform) {
        case 'netease': netease.value = emptyAuth(); break
        case 'bilibili': bilibili.value = emptyAuth(); break
        case 'youtube':
          youtube.value = emptyAuth()
          youtubeSession.value = null
          break
      }
      notifyAuthChanged(platform)
      toast.success(t('settings.logout_success', { platform: platformLabel(platform) }))
    } catch (e) {
      log.error(`Logout ${platform} failed:`, e)
    }
  }

  /** Cookie 粘贴登录（对齐 Android 端） */
  async function loginWithCookies(platform: string, rawCookies: string): Promise<boolean> {
    if (!isAuthPlatform(platform)) return false
    const toast = useToastStore()
    const target = platform === 'netease' ? netease : platform === 'bilibili' ? bilibili : youtube
    const revision = ++authRevisions[platform]
    const request = ++loginSequence
    loggingIn.value = platform
    try {
      const info = await invoke<BackendAuthInfo>('login_with_cookies', { platform, rawCookies })
      if (revision !== authRevisions[platform]) return false
      const mapped = mapAuth(info)
      if (!mapped.loggedIn) return false
      authRevisions[platform]++
      target.value = mapped
      if (platform === 'youtube') {
        youtubeSession.value = null
        youtubeProfileRefreshAttempted.value = false
        if (needsYoutubeProfileRefresh(mapped)) void refreshYoutubeProfile()
      }
      if (mapped.loggedIn) {
        notifyAuthChanged(platform)
        toast.success(t('settings.login_success', { platform: platformLabel(platform) }))
      }
      return true
    } catch (e) {
      if (revision !== authRevisions[platform] || String(e).includes('Authentication superseded')) return false
      toast.error(String(e))
      log.error(`${platform} cookie login failed:`, e)
      return false
    } finally {
      if (request === loginSequence) loggingIn.value = null
    }
  }

  return {
    netease, bilibili, youtube, youtubeSession, loggingIn, statusChecked, statusConfirmed, isAnyLoggedIn,
    checkStatus, refreshYoutubeProfile, verifyYoutubeAccount, loginNetease, loginBilibili, loginYoutube, loginWithCookies,
    notifyAuthChanged, logout,
  }
})
