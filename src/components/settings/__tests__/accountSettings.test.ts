import { reactive, ref } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useAccountSettings, youtubeRenewalSummary } from '@/components/settings/useAccountSettings'
import type { YoutubeSessionStatus } from '@/stores/auth'

const mocks = vi.hoisted(() => ({
  auth: null as null | {
    youtube: { loggedIn: boolean; nickname: string | null; avatarUrl: string | null }
    youtubeSession: YoutubeSessionStatus | null
    verifyYoutubeAccount: () => Promise<boolean>
  },
}))

vi.mock('vue-i18n', () => ({
  useI18n: () => ({
    t: (key: string, params?: Record<string, unknown>) => (params ? `${key}|${JSON.stringify(params)}` : key),
    locale: ref('en'),
  }),
}))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => mocks.auth }))
// 纯函数不碰 store；真实 store 模块在导入时就会读 localStorage
vi.mock('@/stores/settings', () => ({ useSettingsStore: vi.fn() }))
vi.mock('@/stores/sync', () => ({ useSyncStore: vi.fn() }))
vi.mock('@/stores/player', () => ({ usePlayerStore: vi.fn() }))
vi.mock('@/stores/listenTogether', () => ({ useListenTogetherStore: vi.fn() }))

const t = (key: string, params?: Record<string, unknown>) => (params ? `${key}|${JSON.stringify(params)}` : key)
const formatTime = (ms: number) => `at ${ms}`

describe('youtubeRenewalSummary', () => {
  it('describes each renewal state and the time of the last finished check', () => {
    expect(youtubeRenewalSummary(null, t, formatTime)).toBe('')
    expect(youtubeRenewalSummary({ sessionExpired: false, renewal: 'incomplete', checkedAtMs: null }, t, formatTime))
      .toBe('settings.youtube_session_incomplete')
    expect(youtubeRenewalSummary({ sessionExpired: false, renewal: 'waiting', checkedAtMs: null }, t, formatTime))
      .toBe('settings.youtube_session_waiting')
    expect(youtubeRenewalSummary({ sessionExpired: false, renewal: 'checked', checkedAtMs: 5 }, t, formatTime))
      .toBe('settings.youtube_session_checked|{"time":"at 5"}')
    expect(youtubeRenewalSummary({ sessionExpired: true, renewal: 'failed', checkedAtMs: 6 }, t, formatTime))
      .toBe('settings.youtube_session_failed|{"time":"at 6"}')
  })
})

describe('useAccountSettings YouTube verification', () => {
  const status: YoutubeSessionStatus = { sessionExpired: true, renewal: 'checked', checkedAtMs: Date.UTC(2026, 0, 2) }
  let results: Array<boolean | Promise<boolean>>
  let calls: number

  beforeEach(() => {
    results = []
    calls = 0
    mocks.auth = reactive({
      youtube: { loggedIn: true, nickname: 'Fixture', avatarUrl: null },
      youtubeSession: null as YoutubeSessionStatus | null,
      async verifyYoutubeAccount() {
        calls++
        const settled = await (results.shift() ?? true)
        mocks.auth!.youtubeSession = status
        return settled
      },
    })
  })

  it('verifies once per settings page and shows the expired state with the renewal time', async () => {
    const settings = useAccountSettings()

    await settings.verifyYoutubeAccount()
    await settings.verifyYoutubeAccount()

    expect(calls).toBe(1)
    expect(settings.youtubeSessionExpired.value).toBe(true)
    expect(settings.youtubeRenewalText.value)
      .toBe(`settings.youtube_session_checked|${JSON.stringify({ time: new Date(status.checkedAtMs!).toLocaleString('en') })}`)
  })

  it('retries after a failed read and after the account changed', async () => {
    results = [false, true, true]
    const settings = useAccountSettings()

    await settings.verifyYoutubeAccount()
    await settings.verifyYoutubeAccount()
    expect(calls).toBe(2)

    // 重新登录时 store 清空会话状态，新账号要再核对一次
    mocks.auth!.youtubeSession = null
    await settings.verifyYoutubeAccount()
    expect(calls).toBe(3)
  })

  it('skips signed-out accounts and overlapping calls', async () => {
    let finish!: (value: boolean) => void
    results = [new Promise<boolean>(resolve => { finish = resolve })]
    const settings = useAccountSettings()

    const first = settings.verifyYoutubeAccount()
    await settings.verifyYoutubeAccount()
    finish(true)
    await first
    expect(calls).toBe(1)

    mocks.auth!.youtube.loggedIn = false
    mocks.auth!.youtubeSession = null
    await settings.verifyYoutubeAccount()
    expect(calls).toBe(1)
    expect(settings.youtubeSessionExpired.value).toBe(false)
    expect(settings.youtubeRenewalText.value).toBe('')
  })
})
