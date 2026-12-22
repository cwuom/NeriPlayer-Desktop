import { onScopeDispose, ref, shallowRef } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import type { TrackInfo } from '@/types/track'
import {
  HOME_FULL_LIST_LIMIT, NETEASE_HOME_SECTIONS, normalizeHomeSection, type HomePlaylist, type NeteaseHomeSource,
} from '@/modules/library/neteaseHome'
import { parseDailyHistoryDates, parseDailyPage } from '@/modules/netease/dailyRecommend'
import { createLogger } from '@/utils/logger'

const log = createLogger('netease-home-list')

export interface NeteaseHomeListContent {
  songs: TrackInfo[]
  playlists: HomePlaylist[]
  /** 每日推荐每首歌的推荐理由，键是曲目 id */
  reasons: Record<string, string>
}

/** 当天的列表用空字符串表示，历史日推用 `2026-12-15` 这样的日期 */
export const TODAY = ''

const EMPTY: NeteaseHomeListContent = { songs: [], playlists: [], reasons: {} }

async function fetchContent(source: NeteaseHomeSource, date: string): Promise<NeteaseHomeListContent> {
  if (date !== TODAY) {
    return { ...EMPTY, ...parseDailyPage(await invoke<unknown>('get_netease_daily_history_songs', { date }), HOME_FULL_LIST_LIMIT) }
  }
  const raw = await invoke<unknown>('get_netease_home_section', { source, limit: HOME_FULL_LIST_LIMIT })
  if (source === 'daily_recommend') return { ...EMPTY, ...parseDailyPage(raw, HOME_FULL_LIST_LIMIT) }
  const kind = NETEASE_HOME_SECTIONS.find(section => section.key === source)?.kind ?? 'songs'
  return { ...EMPTY, ...normalizeHomeSection(raw, kind, HOME_FULL_LIST_LIMIT) }
}

/**
 * 首页分区「更多」页的数据：先显示首页已有的内容，再换成完整列表；每日推荐还能翻看历史日期。
 * 已有内容时失败不清空列表，只通过 onFailure 告知
 */
export function useNeteaseHomeList(
  source: NeteaseHomeSource,
  seed: () => Pick<NeteaseHomeListContent, 'songs' | 'playlists'>,
  onFailure: (error: unknown) => void,
) {
  const content = shallowRef<NeteaseHomeListContent>(EMPTY)
  const loading = ref(true)
  const refreshing = ref(false)
  /** 一条都没拿到时的失败原因 */
  const error = shallowRef<unknown>(null)
  const dates = ref<string[]>([])
  const selectedDate = ref(TODAY)
  /** 列表里正在显示哪一天；切换日期失败时选中项退回这里 */
  const shownDate = ref(TODAY)
  const history = new Map<string, NeteaseHomeListContent>()
  let generation = 0
  /** 换账号后，旧账号还在路上的日期列表不能再用 */
  let session = 0
  /** 首页那份内容只在刚进页面时能先拿来显示；之后重新开始都是因为登录状态变了，它可能还是上一个账号的 */
  let seedUsable = true

  const hasContent = () => content.value.songs.length + content.value.playlists.length > 0

  function show(date: string, next: NeteaseHomeListContent) {
    content.value = next
    shownDate.value = date
    selectedDate.value = date
    error.value = null
    loading.value = false
    refreshing.value = false
  }

  async function load(date: string) {
    const request = ++generation
    selectedDate.value = date
    loading.value = !hasContent()
    refreshing.value = !loading.value
    error.value = null
    try {
      const next = await fetchContent(source, date)
      if (request !== generation) return
      if (date !== TODAY) history.set(date, next)
      show(date, next)
    } catch (cause) {
      if (request !== generation) return
      log.warn('load failed:', source, date || 'today', cause)
      loading.value = false
      refreshing.value = false
      selectedDate.value = shownDate.value
      if (hasContent()) onFailure(cause)
      else error.value = cause
    }
  }

  /** 历史日推是会员功能，拿不到日期就不显示入口，不打扰用户 */
  async function loadDates() {
    const request = session
    try {
      const loaded = parseDailyHistoryDates(await invoke<unknown>('get_netease_daily_history_dates'))
      if (request === session) dates.value = loaded
    } catch (cause) {
      log.warn('load daily history dates failed:', cause)
    }
  }

  function selectDate(date: string) {
    if (date === selectedDate.value) return
    const cached = history.get(date)
    if (!cached) {
      void load(date)
      return
    }
    generation++
    show(date, cached)
  }

  function reload() {
    return load(selectedDate.value)
  }

  function reset() {
    seedUsable = false
    generation++
    session++
    history.clear()
    dates.value = []
    show(TODAY, EMPTY)
  }

  /** 首次进入和换账号：旧账号的内容立即清空 */
  function start() {
    const initial = seedUsable ? seed() : EMPTY
    reset()
    content.value = { ...EMPTY, ...initial }
    const loaded = load(TODAY)
    if (source === 'daily_recommend') void loadDates()
    return loaded
  }

  onScopeDispose(() => {
    generation++
    session++
  })

  return { content, loading, refreshing, error, dates, selectedDate, shownDate, start, reload, reset, selectDate }
}
