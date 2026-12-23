import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import {
  cachedServerCatalog, emptyServerPage, loadServerCatalog, serverPageSize, SERVER_CATEGORIES,
} from '@/modules/server/browseCache'
import type { ServerProfile } from '@/modules/server/types'
import { filterAndRank, searchValue, trackSearchTokens } from '@/modules/search/textMatcher'
import { useServerStore } from '@/stores/server'
import { createLogger } from '@/utils/logger'

const log = createLogger('server-catalog')
/** 几万首歌逐字过滤会卡输入，停手再算 */
const QUERY_DELAY_MS = 180

/** 音乐库里一台服务器的曲库：整个目录拉到本机，搜索和切换分类都不用再等网络 */
export function useServerCatalog(getQuery: () => string, isActive: () => boolean) {
  const servers = useServerStore()
  const page = shallowRef(emptyServerPage())
  const artwork = shallowRef<Record<string, string>>({})
  const loading = ref(false)
  const error = ref<unknown>(null)
  const query = ref(getQuery().trim())
  let generation = 0
  let queryTimer: ReturnType<typeof setTimeout> | undefined

  /** 列表换成另一份的依据：同一目录刷新时不变，滚动位置和多选都保留 */
  const listKey = computed(() => {
    const profile = servers.libraryProfile
    return `${profile?.id}:${profile?.revision}:${servers.libraryCategory}:${query.value}`
  })

  async function load(force = false) {
    const profile = servers.libraryProfile
    const category = servers.libraryCategory
    if (!profile || !isActive()) return
    const current = ++generation
    loading.value = true
    error.value = null
    try {
      const cached = await cachedServerCatalog(profile, category)
      if (current !== generation) return
      if (cached) page.value = cached
      if (category === 'artists') await refreshArtwork(profile)
      const result = await loadServerCatalog(profile, category, {
        force,
        // 已经有完整的旧目录时等新目录拉全再换，列表不会先变短再变长
        onProgress: (partial) => { if (current === generation && !cached) page.value = partial },
      })
      if (current !== generation) return
      page.value = result
      loading.value = false
      await warmOthers(profile, current)
    } catch (cause) {
      if (current !== generation) return
      log.warn('load catalog failed:', { category, cause })
      error.value = cause
      loading.value = false
    }
  }

  async function refreshArtwork(profile: ServerProfile) {
    const songs = await cachedServerCatalog(profile, 'songs')
    if (servers.libraryProfile?.id === profile.id) artwork.value = songs?.artistArtwork ?? {}
  }

  /** 提前拉好其它分类，切过去就能用；失败时等用户打开那个分类再提示 */
  async function warmOthers(profile: ServerProfile, current: number) {
    for (const category of SERVER_CATEGORIES) {
      if (current !== generation || !isActive()) return
      if (category === servers.libraryCategory) continue
      try {
        await loadServerCatalog(profile, category)
      } catch (cause) {
        log.warn('warm up catalog failed:', { category, cause })
      }
    }
    if (current === generation) await refreshArtwork(profile)
  }

  watch(
    () => [servers.libraryProfile?.id, servers.libraryProfile?.revision, servers.libraryCategory, isActive()] as const,
    (next, previous) => {
      const switched = !previous || next.slice(0, 3).some((value, index) => value !== previous[index])
      if (switched) {
        generation++
        page.value = emptyServerPage()
        loading.value = false
        error.value = null
        if (next[0] !== previous?.[0]) artwork.value = {}
      }
      void load()
    },
    { immediate: true },
  )

  watch(getQuery, (value) => {
    clearTimeout(queryTimer)
    const next = value.trim()
    if (!next) query.value = ''
    else queryTimer = setTimeout(() => { query.value = next }, QUERY_DELAY_MS)
  })

  onScopeDispose(() => {
    generation++
    clearTimeout(queryTimer)
  })

  const albums = computed(() => filterAndRank(
    query.value, page.value.albums, album => [searchValue(album.name), searchValue(album.artist, 4)],
  ))
  const artists = computed(() => filterAndRank(query.value, page.value.artists, artist => [searchValue(artist.name)]))
  const songs = computed(() => filterAndRank(query.value, page.value.songs, trackSearchTokens))
  /** 目录本身是空的，和搜索没有命中分开提示 */
  const isEmpty = computed(() => serverPageSize(page.value) === 0)

  return { listKey, query, albums, artists, songs, artwork, isEmpty, loading, error, load }
}
