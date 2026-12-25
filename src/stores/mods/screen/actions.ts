// 模组写在播放提示旁边的按钮：登录、打开网页，或者打开它自己的页面
import i18n from '@/i18n'
import { targetOf } from '@/modules/mods/page/reader'
import type { ModAction } from '@/modules/mods/source/answers'
import { useModsStore } from '@/stores/mods'
import { setModActionOpener } from '@/stores/mods/app/gates'
import { useModManageStore } from '@/stores/mods/manage'
import { createLogger } from '@/utils/logger'
import { askToOpen } from './dialogs'
import { openModTarget } from './navigation'

const log = createLogger('mods')

function follow({ modId, login, url, page, params }: ModAction): void {
  const mod = useModsStore().find(modId)
  // 提示还在的时候模组可能已经关掉了
  if (!mod?.running) return
  if (login) useModManageStore().signIn(modId)
  else if (url) {
    askToOpen(url, { modId, modName: mod.manifest.name, signal: new AbortController().signal })
      .catch(error => log.warn('the page did not open:', error))
    return
  }
  const target = page ? targetOf({ page, params }) : null
  if (target) openModTarget(modId, target)
}

/** 模组没有给按钮写名字时，按要做的事来 */
export const openModActions = (): void => setModActionOpener(action => ({
  label: action.title || i18n.global.t(action.login ? 'mods.login' : 'mods.open_page_confirm'),
  open: () => follow(action),
}))
