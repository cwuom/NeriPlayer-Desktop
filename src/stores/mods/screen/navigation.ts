// 模组要打开的页面。能不能打开、点的时候该先收起什么都在这里，真正去跳转的是主窗口
import { shallowRef } from 'vue'
import { ModFailure } from '@/modules/mods/failure'
import type { ModOperations } from '@/modules/mods/host'
import { textOf } from '@/modules/mods/read'
import type { ModPageTarget } from '@/modules/mods/types'
import { targetOf } from '@/modules/mods/page/reader'
import { pageSpecOf } from '@/modules/mods/places/bars'
import { useModsStore } from '@/stores/mods'

export const PLAYER_PAGES = ['player', 'cover', 'lyrics', 'queue'] as const
export type PlayerPage = typeof PLAYER_PAGES[number]

/** 主窗口里会跳转的那一头，由 ModOverlays.vue 接上 */
export interface ModNavigation {
  openPage: (modId: string, target: ModPageTarget) => void
  showPlayer: (page: PlayerPage) => void
  openModSettings: (modId: string) => void
}

export const modNavigation = shallowRef<ModNavigation | null>(null)
/** 带内容块的弹窗在这里登记：里面点了要去别处时先收起它，再去打开 */
export const leaveDialog = shallowRef<{ modId: string, close: () => void } | null>(null)

export function openModTarget(modId: string, target: ModPageTarget): void {
  if (leaveDialog.value) leaveDialog.value.close()
  modNavigation.value?.openPage(modId, target)
}

const WRONG_TARGET = 'openPage needs a page id, { page, params }, { playlist }, { album } or { artist }, and params up to 8000 characters'
const isNative = (target: ModPageTarget): boolean => !!(target.playlist ?? target.album ?? target.artist)

export const navigationOperations: ModOperations = {
  'ui.openPage': (input, { modId }) => {
    const target = targetOf(input)
    if (!target) throw new ModFailure(WRONG_TARGET)
    if (!isNative(target) && !pageSpecOf(useModsStore().find(modId), target.page)) throw new ModFailure(`there is no page ${target.page}`)
    openModTarget(modId, target)
  },
  'ui.show': (input) => {
    const wanted = textOf(input.page) ?? ''
    const page = PLAYER_PAGES.find(one => one === wanted)
    if (!page) throw new ModFailure(`unknown page: ${wanted}`)
    modNavigation.value?.showPlayer(page)
  },
}
