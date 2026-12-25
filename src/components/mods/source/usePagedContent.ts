// 模组内容的翻页：探索、搜索、歌单和分区都用同一套，换了内容时晚到的旧结果不算数
import { onActivated, onDeactivated, onScopeDispose, ref, shallowRef, watch, type Ref, type ShallowRef } from 'vue'
import type { ModPage } from '@/modules/mods/source/collections'

const MAX_PAGES = 500

export interface PagedOptions<T> {
  /** 换成另一份内容时改变，null 是现在没有可取的 */
  key: () => string | null
  load: (page: number) => Promise<ModPage<T>>
  join: (old: T, next: T) => T
  /** 用来判断后一页有没有带来新内容 */
  size: (value: T) => number
  /** 换内容以后先等多久，边输入边搜时用 */
  delayMs?: () => number
}

export interface PagedContent<T> {
  value: ShallowRef<T | null>
  loading: Ref<boolean>
  error: ShallowRef<unknown>
  hasMore: Ref<boolean>
  more: () => void
  retry: () => void
  refresh: () => void
}

export function usePagedContent<T>(options: PagedOptions<T>): PagedContent<T> {
  const value: ShallowRef<T | null> = shallowRef(null)
  const loading = ref(false)
  const error = shallowRef<unknown>(null)
  const hasMore = ref(false)
  let page = 0
  let failedPage = 1
  let generation = 0
  let shown = true
  /** 正在显示或者正在取的是哪一份 */
  let current: string | null = null
  let timer: ReturnType<typeof setTimeout> | undefined

  function accept(answer: ModPage<T>, wanted: number): void {
    const old = wanted > 1 ? value.value : null
    const next = old === null ? answer.value : options.join(old, answer.value)
    // 忽略页码的脚本会一直返回同一页，没有新内容就到此为止
    const grew = old === null || options.size(next) > options.size(old)
    value.value = next
    page = wanted
    hasMore.value = answer.hasMore && grew && wanted < MAX_PAGES
  }

  async function load(wanted: number): Promise<void> {
    const turn = ++generation
    loading.value = true
    error.value = null
    try {
      const answer = await options.load(wanted)
      if (turn === generation) accept(answer, wanted)
    } catch (failure) {
      if (turn !== generation) return
      error.value = failure
      failedPage = wanted
    } finally {
      if (turn === generation) loading.value = false
    }
  }

  function stop(): void {
    generation++
    clearTimeout(timer)
    if (loading.value && page === 0) current = null
    loading.value = false
  }

  function start(key: string | null): void {
    stop()
    current = key
    page = 0
    value.value = null
    error.value = null
    hasMore.value = false
    if (key === null) return
    loading.value = true
    const delay = options.delayMs?.() ?? 0
    if (delay > 0) timer = setTimeout(() => void load(1), delay)
    else void load(1)
  }

  watch(options.key, (key) => { if (shown && key !== current) start(key) }, { immediate: true })
  // 页面缓存着的时候不取，回来时内容换过了才重新取
  onActivated(() => {
    shown = true
    if (options.key() !== current) start(options.key())
  })
  onDeactivated(() => {
    shown = false
    stop()
  })
  onScopeDispose(stop)

  return {
    value, loading, error, hasMore,
    more: () => { if (hasMore.value && !loading.value && !error.value) void load(page + 1) },
    retry: () => void load(failedPage),
    /** 原来的内容留着，新的到了再换 */
    refresh: () => { if (current !== null) void load(1) },
  }
}
