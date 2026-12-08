import { computed, onScopeDispose, ref, watch } from 'vue'
import { AUTH_CHANGED_EVENT, useAuthStore } from '@/stores/auth'
import { biliWatchLaterRoute, getBiliAccountMid } from '@/modules/bilibili/biliWatchLater'
import { createLogger } from '@/utils/logger'

const log = createLogger('library')

/**
 * B 站标签顶部的稍后再看入口（对齐 Android LibraryUiState.biliAccountMid）：已登录且拿到账号 mid 才显示，
 * 入口路由带上这个 mid，切换账号后从旧入口打开会被拒绝。返回入口路由，不显示时为 null
 */
export function useBiliWatchLaterEntry() {
  const auth = useAuthStore()
  const accountMid = ref<number | null>(null)
  let generation = 0

  async function refresh() {
    const request = ++generation
    if (!auth.bilibili.loggedIn) {
      accountMid.value = null
      return
    }
    let mid: number | null = null
    try {
      mid = await getBiliAccountMid()
    } catch (error) {
      log.warn('Failed to read the Bilibili account for Watch later:', error)
    }
    if (request === generation) accountMid.value = mid
  }

  // 登录资料补齐 mid 时界面摘要可能不变，只广播登录态事件，也要重查
  function handleAuthChanged(event: Event) {
    if ((event as CustomEvent<{ platform?: string }>).detail?.platform === 'bilibili') void refresh()
  }

  watch(() => auth.bilibili, () => void refresh(), { immediate: true })
  window.addEventListener(AUTH_CHANGED_EVENT, handleAuthChanged)
  onScopeDispose(() => {
    generation++
    window.removeEventListener(AUTH_CHANGED_EVENT, handleAuthChanged)
  })

  return computed(() => (accountMid.value === null ? null : biliWatchLaterRoute(accountMid.value)))
}
