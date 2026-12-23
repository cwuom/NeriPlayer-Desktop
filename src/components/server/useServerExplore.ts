import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import { emptyServerPage, loadServerPage, serverPageSize } from '@/modules/server/browseCache'
import type { ServerBrowseRequest, ServerDiscovery, ServerPage, ServerProfile, ServerSearchKind } from '@/modules/server/types'
import { createLogger } from '@/utils/logger'

const log = createLogger('server-explore')

const PAGE_SIZE = 30
const DEBOUNCE_MS = 300
const MAX_CONCURRENT = 3

/** 每台服务器各自记录进度和失败：慢的那台不会拖住已经返回的结果 */
export interface ServerExploreSection {
  profile: ServerProfile
  page: ServerPage
  nextOffset: number
  loaded: boolean
  loading: boolean
  error: unknown
  /** 正在进行或刚失败的那次请求要的是下一页 */
  more: boolean
}

export interface ServerExploreContext {
  query: string
  kind: ServerSearchKind
  discovery: ServerDiscovery
  profiles: ServerProfile[]
  selectedId: string | null
  /** 不在前台时不发请求 */
  active: boolean
}

function emptySection(profile: ServerProfile): ServerExploreSection {
  return { profile, page: emptyServerPage(), nextOffset: 0, loaded: false, loading: false, error: null, more: false }
}

function requestFor(context: ServerExploreContext, offset: number): ServerBrowseRequest {
  const paging = { offset, size: PAGE_SIZE }
  if (context.query) {
    const kind = { songs: 'songs', albums: 'searchAlbums', artists: 'searchArtists' } as const
    return { kind: kind[context.kind], query: context.query, ...paging }
  }
  return context.discovery === 'random'
    ? { kind: 'random', size: PAGE_SIZE }
    : { kind: 'albums', order: context.discovery, ...paging }
}

function mergePages(previous: ServerPage, next: ServerPage): ServerPage {
  const unique = <T extends { id: string }>(rows: T[]) => [...new Map(rows.map(row => [row.id, row])).values()]
  const merged = {
    ...next,
    songs: unique([...previous.songs, ...next.songs]),
    albums: unique([...previous.albums, ...next.albums]),
    artists: unique([...previous.artists, ...next.artists]),
  }
  // 忽略偏移的服务器会一直返回已经显示过的行，没有新增就到此为止，否则滚动加载停不下来
  return { ...merged, hasMore: next.hasMore && serverPageSize(merged) > serverPageSize(previous) }
}

export function useServerExplore(getContext: () => ServerExploreContext) {
  const context = computed(getContext)
  const sections = shallowRef<ServerExploreSection[]>([])
  const visibleSections = computed(() => {
    const { selectedId } = context.value
    return sections.value.filter(section => !selectedId || section.profile.id === selectedId)
  })
  /** 结果换成另一批的依据，同一批翻页时不变 */
  const resultKey = computed(() => {
    const { query, kind, discovery } = context.value
    return query ? `search:${kind}:${query}` : `discover:${discovery}`
  })
  const round = ref(0)

  let generation = 0
  let running = 0
  const queue: Array<() => void> = []
  let debounceTimer: ReturnType<typeof setTimeout> | undefined

  function patch(id: string, change: Partial<ServerExploreSection>) {
    sections.value = sections.value.map(section => (section.profile.id === id ? { ...section, ...change } : section))
  }

  /** 作废进行中的请求：命令发出去就收不回来，晚到的结果靠 generation 丢弃 */
  function cancel() {
    generation++
    clearTimeout(debounceTimer)
    queue.length = 0
    if (sections.value.some(section => section.loading)) {
      sections.value = sections.value.map(section => ({ ...section, loading: false }))
    }
  }

  async function withSlot(task: () => Promise<void>) {
    if (running >= MAX_CONCURRENT) await new Promise<void>(resolve => queue.push(resolve))
    running++
    try {
      await task()
    } finally {
      running--
      queue.shift()?.()
    }
  }

  function load(id: string, options: { more?: boolean, force?: boolean } = {}) {
    const { more = false, force = false } = options
    const section = sections.value.find(item => item.profile.id === id)
    if (!section || !context.value.active || section.loading || (more && !section.page.hasMore)) return
    const current = generation
    const offset = more ? section.nextOffset : 0
    const request = requestFor(context.value, offset)
    patch(id, { loading: true, error: null, more })
    void withSlot(async () => {
      if (current !== generation) return
      try {
        const page = await loadServerPage(section.profile, request, { force })
        if (current !== generation) return
        patch(id, {
          page: more ? mergePages(section.page, page) : page,
          nextOffset: offset + serverPageSize(page),
          loaded: true, loading: false, more: false,
        })
      } catch (error) {
        if (current !== generation) return
        log.warn('load server results failed:', { kind: request.kind, offset, error })
        patch(id, { loading: false, error })
      }
    })
  }

  function loadVisible(force = false) {
    for (const section of visibleSections.value) {
      if (force || !section.loaded) load(section.profile.id, { force })
    }
  }

  function reset() {
    cancel()
    sections.value = context.value.profiles.map(emptySection)
    round.value++
  }

  watch(
    () => {
      const { profiles, selectedId, active, query } = context.value
      const accounts = profiles.map(profile => `${profile.id}:${profile.revision}:${profile.label}`).join('|')
      return { accounts, results: resultKey.value, selectedId, active, query }
    },
    (next, previous) => {
      if (next.accounts !== previous?.accounts || next.results !== previous?.results) reset()
      else cancel()
      if (!next.active) return
      // 边输入边搜时等用户停手，换分类、换服务器立即加载
      if (next.query && next.query !== previous?.query) debounceTimer = setTimeout(loadVisible, DEBOUNCE_MS)
      else loadVisible()
    },
    { immediate: true },
  )
  onScopeDispose(cancel)

  return {
    sections,
    visibleSections,
    listKey: computed(() => `${resultKey.value}:${round.value}`),
    refreshAll: () => {
      cancel()
      loadVisible(true)
    },
    refresh: (id: string) => load(id, { force: true }),
    loadMore: (id: string) => load(id, { more: true }),
    retry: (id: string) => load(id, { force: true, more: sections.value.some(item => item.profile.id === id && item.more) }),
  }
}
