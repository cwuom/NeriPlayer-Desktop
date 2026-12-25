// 搜索框下面的联想词，没有关键词时是大家在搜的。取不到就不显示，不打扰正在打字的人
import { onScopeDispose, shallowRef, watch } from 'vue'
import type { ModSourceEntry } from '@/stores/mods/sources'
import { suggestWords } from '@/stores/mods/catalog'
import { createLogger } from '@/utils/logger'

const log = createLogger('mods')
const TYPING_PAUSE_MS = 250

export function useModSuggestions(entry: () => ModSourceEntry | null, text: () => string) {
  /** 新的词到之前留着旧的，一边打字一边闪会看不清 */
  const words = shallowRef<string[]>([])
  const hot = new Map<string, string[]>()
  let turn = 0
  let timer: ReturnType<typeof setTimeout> | undefined

  async function ask({ modId, owner }: ModSourceEntry, query: string): Promise<void> {
    const mine = ++turn
    const found = await suggestWords(modId, query).catch((error: unknown) => {
      log.warn('suggestions failed:', error)
      return []
    })
    if (!query && found.length) hot.set(owner, found)
    if (mine === turn) words.value = found
  }

  function show(source: ModSourceEntry | null, query: string, sameSource: boolean): void {
    clearTimeout(timer)
    turn++
    if (!sameSource || !source) words.value = []
    if (!source) return
    const known = query ? undefined : hot.get(source.owner)
    if (known) words.value = known
    else timer = setTimeout(() => void ask(source, query), query ? TYPING_PAUSE_MS : 0)
  }

  watch(() => {
    const source = entry()
    return { owner: source?.suggests ? source.owner : null, query: text().trim() }
  }, (next, old) => {
    if (next.owner !== old?.owner || next.query !== old?.query) show(next.owner === null ? null : entry(), next.query, next.owner === old?.owner)
  }, { immediate: true })
  onScopeDispose(() => {
    clearTimeout(timer)
    turn++
  })

  return words
}
