// 装着的全部模组。只从后端读，改动都走 `@/modules/mods/api`，改完后端会通知再读一次
import { computed, ref, shallowRef } from 'vue'
import { defineStore } from 'pinia'
import { connectMods, listMods, setBusyMods, setModLanguage } from '@/modules/mods/api'
import type { InstalledMod, ModPermissionId } from '@/modules/mods/types'
import { createLogger } from '@/utils/logger'

const log = createLogger('mods')

export const modAllows = (mod: InstalledMod, permission: ModPermissionId): boolean =>
  mod.running && mod.allowed.includes(permission)

export const useModsStore = defineStore('mods', () => {
  const mods = shallowRef<InstalledMod[]>([])
  const ready = ref(false)
  let reading: Promise<void> | null = null
  let again = false

  const running = computed(() => mods.value.filter(mod => mod.running))
  /** 有自己音源的，按装上的先后 */
  const sources = computed(() => running.value.filter(mod => mod.contributions.source && modAllows(mod, 'source')))
  const find = (id: string): InstalledMod | null => mods.value.find(mod => mod.manifest.id === id) ?? null
  const withPermission = (permission: ModPermissionId): InstalledMod[] =>
    running.value.filter(mod => mod.allowed.includes(permission))

  async function connect(language: string): Promise<void> {
    try {
      mods.value = await connectMods(language)
      ready.value = true
    } catch (error) {
      log.warn('mods are not available:', error)
    }
  }

  async function read(): Promise<void> {
    do {
      again = false
      try {
        mods.value = await listMods()
      } catch (error) {
        log.warn('mods could not be read:', error)
      }
    } while (again)
  }

  /** 读的工夫里又变了，读完接着再读一次 */
  function refresh(): Promise<void> {
    if (reading) again = true
    reading ??= read().finally(() => { reading = null })
    return reading
  }

  async function speak(language: string): Promise<void> {
    try {
      await setModLanguage(language)
    } catch (error) {
      log.warn('mods did not change language:', error)
    }
  }

  // 正在放的歌、开着的页面是谁的，几处各报各的，合在一起交给后端，它们不会因为闲置被关掉
  const busy = new Map<string, readonly string[]>()
  let reported = ''

  function setBusy(place: string, modIds: readonly string[]): void {
    if (modIds.length) busy.set(place, modIds)
    else busy.delete(place)
    const all = [...new Set([...busy.values()].flat())].sort()
    if (all.join('\n') === reported) return
    reported = all.join('\n')
    setBusyMods(all).catch(error => log.warn('busy mods were not reported:', error))
  }

  return { mods, ready, running, sources, find, withPermission, connect, refresh, speak, setBusy }
})
