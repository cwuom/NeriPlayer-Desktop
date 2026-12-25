// 收藏模组音源的歌单、专辑，关注歌手以后，也告诉平台一声
import i18n from '@/i18n'
import { callMod } from '@/modules/mods/api'
import type { ModTarget } from '@/modules/mods/source/collections'
import { isSignedIn, offers, sourceNameOf } from '@/modules/mods/source/offers'
import { useToastStore } from '@/stores/toast'
import { createLogger } from '@/utils/logger'
import { useModsStore } from './index'

const log = createLogger('mods')
const WRITE_MS = 60_000

/** 应用自己的收藏已经改好了，平台没改成只说一声。离开页面以后也会做完 */
export async function tellSaved({ modId, kind, id, title }: ModTarget, saved: boolean): Promise<void> {
  const mod = useModsStore().find(modId)
  if (!mod || !offers(mod, 'save') || !isSignedIn(mod)) return
  try {
    await callMod(modId, 'source.save', { target: { type: kind, id, title }, saved }, { timeoutMs: WRITE_MS, waiting: true })
  } catch (error) {
    log.warn('telling the source failed:', error)
    useToastStore().error(i18n.global.t('mods.save_failed', [sourceNameOf(mod)]))
  }
}
