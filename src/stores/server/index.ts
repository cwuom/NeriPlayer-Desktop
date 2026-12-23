// 自建音乐服务器的账号，以及音乐库、探索页里正在看的服务器和分类。账号与密码由后端加密保存，这里只有展示用的资料
import { computed, ref, shallowRef } from 'vue'
import { defineStore } from 'pinia'
import { addServer, listServers, removeServer, updateServer, type NewServer } from '@/modules/server/api'
import { retainServerSnapshots, type ServerCategory } from '@/modules/server/browseCache'
import type { ServerDiscovery, ServerProfile, ServerSearchKind } from '@/modules/server/types'
import { createLogger } from '@/utils/logger'

const log = createLogger('server-store')

export const useServerStore = defineStore('server', () => {
  const profiles = shallowRef<ServerProfile[]>([])
  /** 成功读到过一次账号；在此之前空列表不代表没有服务器 */
  const loaded = ref(false)
  const loading = ref(false)
  const loadError = ref<unknown>(null)
  let request: Promise<void> | null = null
  let revision = 0

  const enabledProfiles = computed(() => profiles.value.filter(profile => profile.enabled))
  const hasServers = computed(() => enabledProfiles.value.length > 0)

  const pickedProfileId = ref<string | null>(null)
  const libraryCategory = ref<ServerCategory>('albums')
  const libraryProfile = computed(() =>
    enabledProfiles.value.find(profile => profile.id === pickedProfileId.value) ?? enabledProfiles.value[0] ?? null,
  )
  /** null 表示全部服务器 */
  const exploreProfileId = ref<string | null>(null)
  const exploreKind = ref<ServerSearchKind>('songs')
  const exploreDiscovery = ref<ServerDiscovery>('newest')

  function apply(next: ServerProfile[]) {
    revision++
    retainServerSnapshots(next.filter(profile => profile.enabled))
    profiles.value = next
    if (!profileById(exploreProfileId.value ?? '')) exploreProfileId.value = null
    loaded.value = true
    loadError.value = null
  }

  async function read() {
    loading.value = true
    const started = revision
    try {
      const next = await listServers()
      // 读取期间账号已经增删改过，这份列表是旧的
      if (started === revision) apply(next)
    } catch (error) {
      log.warn('load servers failed:', error)
      if (started === revision) loadError.value = error
    } finally {
      loading.value = false
    }
  }

  /** 各页面进入时都会调用：读到过就不再问后端 */
  function ensureLoaded(): Promise<void> {
    if (loaded.value) return Promise.resolve()
    request ??= read().finally(() => { request = null })
    return request
  }

  async function add(server: NewServer): Promise<ServerProfile> {
    const profile = await addServer(server)
    apply([...profiles.value.filter(item => item.id !== profile.id), profile])
    return profile
  }

  async function update(profile: ServerProfile, label: string, password: string): Promise<ServerProfile> {
    const next = await updateServer(profile, label, password)
    apply(profiles.value.map(item => (item.id === next.id ? next : item)))
    return next
  }

  async function remove(profile: ServerProfile): Promise<void> {
    await removeServer(profile.id)
    apply(profiles.value.filter(item => item.id !== profile.id))
  }

  const profileById = (id: string): ServerProfile | null =>
    enabledProfiles.value.find(profile => profile.id === id) ?? null

  return {
    profiles, loaded, loading, loadError, enabledProfiles, hasServers,
    pickedProfileId, libraryCategory, libraryProfile,
    exploreProfileId, exploreKind, exploreDiscovery,
    ensureLoaded, add, update, remove, profileById,
  }
})
