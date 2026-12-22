// @vitest-environment happy-dom
import { effectScope, nextTick } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createInvokeRouter, deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import { AUTH_CHANGED_EVENT, useAuthStore } from '@/stores/auth'
import { useBiliWatchLaterEntry } from '../useBiliWatchLaterEntry'

const mocks = vi.hoisted(() => ({ router: null as ReturnType<typeof createInvokeRouter> | null }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('@/stores/auth', async () => {
  const { reactive } = await import('vue')
  const auth = reactive({ bilibili: { loggedIn: false, nickname: null as string | null, avatarUrl: null } })
  return { AUTH_CHANGED_EVENT: 'neri:auth-changed', useAuthStore: () => auth }
})
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

const route = (mid: number) => ({ name: 'bili-playlist', params: { mediaId: String(mid) }, query: { kind: 'watch_later' } })

describe('useBiliWatchLaterEntry', () => {
  const auth = useAuthStore()
  let router: ReturnType<typeof createInvokeRouter>
  let scope: ReturnType<typeof effectScope>

  function signIn(nickname: string) {
    auth.bilibili = { loggedIn: true, accountId: null, nickname, avatarUrl: null }
  }

  beforeEach(() => {
    router = createInvokeRouter()
    mocks.router = router
    auth.bilibili = { loggedIn: false, accountId: null, nickname: null, avatarUrl: null }
    scope = effectScope()
  })

  afterEach(() => scope.stop())

  it('shows the entry only for a signed-in account whose mid is known', async () => {
    const entry = scope.run(() => useBiliWatchLaterEntry())!
    await flushPromises()
    expect(entry.value).toBeNull()
    expect(router.callsOf('get_bili_account_mid')).toEqual([])

    router.on('get_bili_account_mid', () => 7)
    signIn('A')
    await nextTick()
    await flushPromises()
    expect(entry.value).toEqual(route(7))

    auth.bilibili = { loggedIn: false, accountId: null, nickname: null, avatarUrl: null }
    await nextTick()
    await flushPromises()
    expect(entry.value).toBeNull()
  })

  it('reads the mid again once the profile refresh fills it in', async () => {
    router.on('get_bili_account_mid', () => null, () => 7)
    signIn('A')
    const entry = scope.run(() => useBiliWatchLaterEntry())!
    await flushPromises()
    expect(entry.value).toBeNull()

    window.dispatchEvent(new CustomEvent(AUTH_CHANGED_EVENT, { detail: { platform: 'netease' } }))
    await flushPromises()
    expect(router.callsOf('get_bili_account_mid')).toHaveLength(1)

    window.dispatchEvent(new CustomEvent(AUTH_CHANGED_EVENT, { detail: { platform: 'bilibili' } }))
    await flushPromises()
    expect(entry.value).toEqual(route(7))
  })

  it('keeps the entry of the account signed in last when an older lookup answers late', async () => {
    const previous = deferred<number>()
    router.on('get_bili_account_mid', () => previous.promise, () => 8)
    signIn('A')
    const entry = scope.run(() => useBiliWatchLaterEntry())!
    await flushPromises()

    signIn('B')
    await nextTick()
    await flushPromises()
    previous.resolve(7)
    await flushPromises()

    expect(entry.value).toEqual(route(8))
  })
})
