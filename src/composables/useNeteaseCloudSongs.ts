import { onScopeDispose, ref, shallowRef } from 'vue'
import type { TrackInfo } from '@/types/track'
import { AUTH_CHANGED_EVENT, type AuthChangedDetail } from '@/stores/auth'
import {
  fetchNeteaseCloudPage,
  isNeteaseCloudLoginRequired,
  loadNeteaseCloudPages,
  type NeteaseCloudPage,
  type NeteaseCloudSnapshot,
} from '@/modules/netease/cloudSongs'

/**
 * 云盘页状态：刷新时保留旧列表直到新的第一页到达；离开页面后作废在途请求并释放列表
 * （云盘可能有上千首，对齐 Android NeteaseCloudViewModel.stop）
 */
export function useNeteaseCloudSongs(fetchPage: (offset: number) => Promise<NeteaseCloudPage> = fetchNeteaseCloudPage) {
  const tracks = shallowRef<TrackInfo[]>([])
  // 页面挂载后立刻开始拉取，首帧就按加载中显示，避免闪出空列表
  const loading = ref(true)
  const refreshing = ref(false)
  const loadingMore = ref(false)
  const incomplete = ref(false)
  const loginRequired = ref(false)
  /** 一首都没拿到时的失败原因；已有列表时失败只标记 failed，继续显示旧列表 */
  const error = ref<string | null>(null)
  const failed = ref(false)
  const totalCount = ref(0)
  const usedBytes = ref(0)
  const maxBytes = ref(0)
  let generation = 0

  function apply(snapshot: NeteaseCloudSnapshot) {
    tracks.value = snapshot.tracks
    totalCount.value = snapshot.totalCount
    usedBytes.value = snapshot.usedBytes
    maxBytes.value = snapshot.maxBytes
    incomplete.value = snapshot.incomplete
    loadingMore.value = snapshot.loadingMore
    loading.value = false
    refreshing.value = false
  }

  function reset() {
    apply({ tracks: [], totalCount: 0, usedBytes: 0, maxBytes: 0, incomplete: false, loadingMore: false })
  }

  function fail(cause: unknown) {
    if (isNeteaseCloudLoginRequired(cause)) {
      reset()
      loginRequired.value = true
    } else if (tracks.value.length) {
      failed.value = true
    } else {
      error.value = String(cause ?? '')
    }
  }

  async function reload() {
    const current = ++generation
    const hasTracks = tracks.value.length > 0
    loading.value = !hasTracks
    refreshing.value = hasTracks
    loadingMore.value = false
    loginRequired.value = false
    failed.value = false
    error.value = null
    try {
      const result = await loadNeteaseCloudPages(fetchPage, apply, () => current === generation)
      if (result) apply(result)
    } catch (cause) {
      if (current === generation) fail(cause)
    } finally {
      if (current === generation) {
        loading.value = false
        refreshing.value = false
        loadingMore.value = false
      }
    }
  }

  function stop() {
    generation += 1
    reset()
  }

  /** 网易云换了账号：旧账号的列表立即清空、在途请求作废，再按当前登录态重新加载 */
  function switchAccount() {
    stop()
    return reload()
  }

  onScopeDispose(stop)

  return {
    tracks, loading, refreshing, loadingMore, incomplete, loginRequired, error, failed,
    totalCount, usedBytes, maxBytes, reload, stop, switchAccount,
  }
}

/** 在当前作用域内订阅网易云账号变化；只补齐资料、账号没换的广播不算 */
export function onNeteaseAccountChanged(
  listener: () => void,
  target: Pick<EventTarget, 'addEventListener' | 'removeEventListener'> = window,
): void {
  const handle = (event: Event) => {
    const detail = (event as CustomEvent<Partial<AuthChangedDetail> | undefined>).detail
    if (detail?.platform === 'netease' && detail.accountChanged !== false) listener()
  }
  target.addEventListener(AUTH_CHANGED_EVENT, handle)
  onScopeDispose(() => target.removeEventListener(AUTH_CHANGED_EVENT, handle))
}
