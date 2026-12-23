import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRoute } from 'vue-router'
import { useSettingsStore } from '@/stores/settings'
import { libraryTabDisplayOrder, libraryTabFromQuery, type LibraryTabKey } from '@/modules/library/libraryTabOrder'

export interface LibraryTab { label: string; key: LibraryTabKey; icon?: string; brandIcon?: string }

export type NeteaseCategory = 'playlists' | 'albums'

/** 标签的名称与图标；资料库顶部 tab 和设置页的排序列表共用 */
export function useLibraryTabMeta() {
  const { t } = useI18n()
  return (key: LibraryTabKey): LibraryTab => {
    switch (key) {
      case 'local': return { key, label: t('library.tab_local'), icon: 'folder_open' }
      case 'favorite': return { key, label: t('library.tab_favorites'), icon: 'favorite' }
      case 'my_music': return { key, label: t('server.title'), icon: 'dns' }
      case 'downloads': return { key, label: t('library.tab_downloads'), icon: 'download' }
      // 网易云歌单与专辑合成一个板块，内部再分类（对齐 Android
      // LibraryTab.NETEASEALBUM.asVisibleLibraryTab() == NETEASE）
      case 'netease': return { key, label: t('library.tab_netease'), brandIcon: '/icons/ic_netease.svg' }
      case 'bilibili': return { key, label: t('library.bilibili_favorites'), brandIcon: '/icons/ic_bilibili.svg' }
      case 'youtube_music': return { key, label: 'YouTube Music', brandIcon: '/icons/ic_youtube.svg' }
    }
  }
}

/** 资料库顶部 tab：按设置里的顺序排列、路由 query 同步，以及按 tab 分别保存的搜索关键词 */
export function useLibraryTabs() {
  const route = useRoute()
  const settings = useSettingsStore()
  const tabMeta = useLibraryTabMeta()

  const tabs = computed<LibraryTab[]>(() => libraryTabDisplayOrder(settings.libraryTabOrder).map(tabMeta))
  const neteaseCategory = ref<NeteaseCategory>('playlists')
  if (route.query.tab === 'netease_albums') neteaseCategory.value = 'albums'

  // 还没选过标签时停在排序后的第一个：设置稍后读入或改了顺序，也跟着换到新的第一个
  // （对齐 Android libraryTabPageOf）；选过之后按标签记住，顺序再变也不跳走
  const pickedTab = ref<LibraryTabKey | null>(libraryTabFromQuery(route.query.tab))
  const activeTab = computed<LibraryTabKey>({
    get: () => pickedTab.value ?? tabs.value[0].key,
    set: (key) => { pickedTab.value = key },
  })

  // 监听路由 query 变化（同页面内导航）；旧的 netease_albums / netease_playlists 仍可用
  watch(() => route.query.tab, (tab) => {
    const key = libraryTabFromQuery(tab)
    if (!key) return
    pickedTab.value = key
    if (tab === 'netease_albums') neteaseCategory.value = 'albums'
    else if (tab === 'netease_playlists') neteaseCategory.value = 'playlists'
  })

  // 每个 tab 的搜索（对齐 Android 各库页顶部的搜索栏）
  //
  // 按 tab 分别保存关键词，切回来时不会丢；本地页的歌手分类复用同一个
  // 搜索框实例（位置、尺寸不变，避免布局跳动），但绑定到歌手专用的
  // 关键词（要同时匹配歌手与其名下曲目）
  const tabQueries = ref<Partial<Record<LibraryTabKey, string>>>({})
  const tabQuery = computed({
    get: () => tabQueries.value[activeTab.value] ?? '',
    set: (value: string) => { tabQueries.value = { ...tabQueries.value, [activeTab.value]: value } },
  })

  return { tabs, neteaseCategory, activeTab, tabQuery }
}
