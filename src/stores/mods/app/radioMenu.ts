// 模组音源的歌，菜单里可以从这一首开始一直放相近的。正在放它的电台时，这一项变成停止
import i18n from '@/i18n'
import { modSongRefOf } from '@/modules/mods/songRef'
import type { TrackInfo } from '@/types/track'
import { createContextMenuItem, type ContextMenuItem } from '@/utils/contextMenu'
import { useModsStore } from '../index'
import { canStartRadio, useModRadioStore } from './radio'

const RADIO = 'mod-radio'

/** 这首歌的音源能不能接着放相近的，不能时是 null */
function radioMod(track: TrackInfo) {
  const ref = modSongRefOf(track)
  const mod = ref && useModsStore().running.find(({ manifest }) => manifest.id === ref.modId)
  return mod && canStartRadio(mod, track) ? mod : null
}

export function radioMenuItems(track: TrackInfo): ContextMenuItem[] {
  const mod = radioMod(track)
  if (!mod) return []
  const { t } = i18n.global
  return [useModRadioStore().phaseOf(mod.manifest.id) === 'off'
    ? createContextMenuItem(t('mods.play_similar'), { id: RADIO, icon: 'radio', note: t('mods.play_similar_about') })
    : createContextMenuItem(t('roaming.stop'), { id: RADIO, icon: 'stop_circle' })]
}

/** 点的是这一项时去做，返回 false 说明不是 */
export function runRadioMenuItem(key: string | undefined, track: TrackInfo): boolean {
  if (key !== RADIO) return false
  const mod = radioMod(track)
  if (!mod) return true
  const radio = useModRadioStore()
  const { id } = mod.manifest
  if (radio.phaseOf(id) === 'off') radio.start({ id, seed: track, byScript: false })
  else radio.stop(id)
  return true
}
