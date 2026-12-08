import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useAuthStore, type YoutubeSessionStatus } from '@/stores/auth'
import { formatSyncTime } from './useSyncSettings'

export type CookieLoginPlatform = 'netease' | 'bilibili' | 'youtube'

/** 账号卡上的后台续期说明（对齐 Android youTubeSessionRenewalSummary）；没有状态时不显示 */
export function youtubeRenewalSummary(
  status: YoutubeSessionStatus | null,
  t: (key: string, params?: Record<string, unknown>) => string,
  formatTime: (ms: number) => string,
): string {
  if (!status) return ''
  const time = status.checkedAtMs ? formatTime(status.checkedAtMs) : ''
  switch (status.renewal) {
    case 'incomplete': return t('settings.youtube_session_incomplete')
    case 'waiting': return t('settings.youtube_session_waiting')
    case 'checked': return t('settings.youtube_session_checked', { time })
    case 'failed': return t('settings.youtube_session_failed', { time })
  }
}

/** 平台账号分区：登录状态、头像兜底、退出确认与 Cookie 登录入口 */
export function useAccountSettings() {
  const { t, locale } = useI18n()
  const auth = useAuthStore()

  // 头像地址可能短暂失效，记录具体失败地址，换地址后仍允许重新加载
  const failedAvatarUrls = ref<Record<string, string | null>>({})

  function isAvatarLoadFailed(platform: string, avatarUrl: string | null) {
    return Boolean(avatarUrl && failedAvatarUrls.value[platform] === avatarUrl)
  }

  function handleAvatarError(platform: string, avatarUrl: string | null) {
    if (!avatarUrl) return
    failedAvatarUrls.value = { ...failedAvatarUrls.value, [platform]: avatarUrl }
  }

  // 平台账号配置
  const platformAccounts = computed(() => [
    { key: 'netease', label: t('settings.netease_account'), iconSvg: '/icons/ic_netease.svg', auth: auth.netease, login: auth.loginNetease },
    { key: 'bilibili', label: t('settings.bilibili_account'), iconSvg: '/icons/ic_bilibili.svg', auth: auth.bilibili, login: auth.loginBilibili },
    { key: 'youtube', label: t('settings.youtube_account'), iconSvg: '/icons/ic_youtube.svg', auth: auth.youtube, login: auth.loginYoutube },
  ] as const)

  const youtubeSessionExpired = computed(() => auth.youtube.loggedIn && auth.youtubeSession?.sessionExpired === true)
  const youtubeRenewalText = computed(() => auth.youtube.loggedIn
    ? youtubeRenewalSummary(auth.youtubeSession, t, ms => formatSyncTime(ms, locale.value))
    : '')

  // 每次打开设置页只核对一次；读取失败或换了账号（会话状态被清空）时下次进入账号分区再核对
  let youtubeVerified = false
  let youtubeVerifying = false
  async function verifyYoutubeAccount() {
    if (!auth.youtube.loggedIn || youtubeVerifying || (youtubeVerified && auth.youtubeSession)) return
    youtubeVerifying = true
    try {
      youtubeVerified = await auth.verifyYoutubeAccount()
    } finally {
      youtubeVerifying = false
    }
  }

  // 退出登录确认对话框
  const showLogoutConfirm = ref(false)
  const logoutTargetKey = ref('')
  const logoutTargetLabel = ref('')
  const showCookieLogin = ref(false)
  const cookieLoginPlatform = ref<CookieLoginPlatform>('netease')

  function requestLogout(key: string, label: string) {
    logoutTargetKey.value = key
    logoutTargetLabel.value = label
    showLogoutConfirm.value = true
  }

  async function confirmLogout() {
    showLogoutConfirm.value = false
    await auth.logout(logoutTargetKey.value)
  }

  return {
    isAvatarLoadFailed,
    handleAvatarError,
    platformAccounts,
    youtubeSessionExpired,
    youtubeRenewalText,
    verifyYoutubeAccount,
    showLogoutConfirm,
    logoutTargetLabel,
    showCookieLogin,
    cookieLoginPlatform,
    requestLogout,
    confirmLogout,
  }
}

export type AccountSettings = ReturnType<typeof useAccountSettings>
