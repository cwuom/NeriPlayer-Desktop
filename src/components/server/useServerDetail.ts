import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import { useRoute } from 'vue-router'
import { cachedServerPage, emptyServerPage, loadServerPage } from '@/modules/server/browseCache'
import type { ServerPage } from '@/modules/server/types'
import { useServerStore } from '@/stores/server'
import { createLogger } from '@/utils/logger'

const log = createLogger('server-detail')

/** 专辑、歌单、歌手详情共用：先显示上次的快照，再按新鲜度更新；标题和封面在数据到达前用地址里带来的 */
export function useServerDetail(
  kind: 'album' | 'playlist' | 'artist',
  getHeader: (page: ServerPage) => { name: string, coverUrl: string | null } | undefined,
) {
  const route = useRoute()
  const servers = useServerStore()
  const page = shallowRef(emptyServerPage())
  /** 已经有内容或确认过为空 */
  const ready = ref(false)
  const loading = ref(false)
  const error = ref<unknown>(null)
  let generation = 0

  const queryText = (key: string) => {
    const value = route.query[key]
    return typeof value === 'string' ? value : ''
  }
  // 离开时路由先变，标题仍要留到页面收起
  const hint = shallowRef({ name: '', artist: '', cover: '' })

  async function load(force = false) {
    const current = ++generation
    loading.value = true
    error.value = null
    try {
      await servers.ensureLoaded()
      if (current !== generation) return
      const profile = servers.profileById(String(route.params.profileId ?? ''))
      if (!profile) throw servers.loadError ?? new Error('subsonic:unavailable')
      const request = { kind, id: String(route.params.id ?? '') }
      const cached = force ? null : await cachedServerPage(profile, request)
      if (current !== generation) return
      if (cached) {
        page.value = cached
        ready.value = true
      }
      const fresh = await loadServerPage(profile, request, { force })
      if (current !== generation) return
      page.value = fresh
      ready.value = true
    } catch (cause) {
      if (current !== generation) return
      log.warn('load server detail failed:', { kind, cause })
      error.value = cause
    } finally {
      if (current === generation) loading.value = false
    }
  }

  watch(
    () => [route.name, route.params.profileId, route.params.id],
    () => {
      if (route.name !== `server-${kind}`) return
      page.value = emptyServerPage()
      ready.value = false
      hint.value = { name: queryText('name'), artist: queryText('artist'), cover: queryText('cover') }
      void load()
    },
    { immediate: true },
  )
  onScopeDispose(() => { generation++ })

  const header = computed(() => getHeader(page.value))
  return {
    page,
    title: computed(() => header.value?.name || hint.value.name),
    // 服务器没给歌手图时，列表页可能已经找到了歌曲封面顶替
    coverUrl: computed(() => header.value?.coverUrl || hint.value.cover),
    fallbackArtist: computed(() => hint.value.artist),
    ready, loading, error, load,
  }
}
