// 播放页上哪些地方要按模组的来。用户关掉了动态背景，或者显卡驱动不稳的电脑上，模组的着色器都不画
import { computed, defineAsyncComponent, watch, type ComputedRef } from 'vue'
import { MAX_LAYERS, type OwnedEffect } from '@/modules/mods/look/appearance'
import { CoverMotion } from '@/modules/mods/look/coverMotion'
import { useModLookStore } from '@/stores/mods/look'
import { useSettingsStore } from '@/stores/settings'

/** 着色器从播放页读到的东西。音量和节拍每一帧都在变，用函数来读，页面不用跟着重新渲染 */
export interface ModScene {
  playing: boolean
  audioReactive: boolean
  soundRevision: number
  /** 被整页的面板挡住了，不用画 */
  suspended: boolean
  coverUrl: string
  /** 播放页的强调色，红绿蓝都是 0 到 1 */
  accent: readonly number[]
  level: () => number
  beat: () => number
}

/** 同时掉帧时先停最不要紧的：封面效果、排在后面的动效、排在前面的动效，最后才是背景 */
export const COVER_PATIENCE = 1
const LAYER_PATIENCE = 2
export const BACKGROUND_PATIENCE = LAYER_PATIENCE + MAX_LAYERS
export const LAYER_PIXELS = 900
export const BACKGROUND_PIXELS = 540
export const layerPatience = (index: number): number => LAYER_PATIENCE + MAX_LAYERS - 1 - index

// 没有模组时这些都不会载入
export const ModShaderCanvas = defineAsyncComponent(() => import('./ModShaderCanvas.vue'))
export const ModPlayerLayers = defineAsyncComponent(() => import('./ModPlayerLayers.vue'))
export const ModCoverDeck = defineAsyncComponent(() => import('./ModCoverDeck.vue'))

/** `rgb(r, g, b)` 或 `#rrggbb`，读不出来时用白色 */
export function accentOf(color: string): number[] {
  const hex = /^#([0-9a-f]{6})$/i.exec(color.trim())?.[1]
  const parts = hex ? hex.match(/../g)?.map(part => Number.parseInt(part, 16)) : color.match(/[\d.]+/g)?.slice(0, 3).map(Number)
  return parts?.length === 3 ? parts.map(part => part / 255) : [1, 1, 1]
}

interface ModVisuals {
  background: ComputedRef<OwnedEffect | null>
  layers: ComputedRef<readonly OwnedEffect[]>
  cover: ComputedRef<OwnedEffect | null>
  /** 手机上只改手指拖动的那种，在电脑上没有东西可改 */
  coverMotion: ComputedRef<CoverMotion | null>
}

export function useModVisuals(): ModVisuals {
  const look = useModLookStore()
  const settings = useSettingsStore()
  const canDraw = computed(() => settings.dynamicBackground && !document.documentElement.classList.contains('nvidia-compat'))
  const wanted = computed(() => {
    const { background, layers, cover } = look.appearance
    return [background?.shader, ...layers, cover].filter((effect): effect is OwnedEffect => !!effect)
  })
  watch([wanted, canDraw], ([effects, can]) => {
    if (can) return
    for (const { modId } of effects) look.mention(modId, 'effects are not drawn: the dynamic background is off, or the graphics driver is not reliable')
  }, { immediate: true })
  return {
    background: computed(() => (canDraw.value ? look.appearance.background?.shader ?? null : null)),
    layers: computed(() => (canDraw.value ? look.appearance.layers : [])),
    cover: computed(() => (canDraw.value ? look.appearance.cover : null)),
    coverMotion: computed(() => (look.appearance.coverMotion?.always ? new CoverMotion(look.appearance.coverMotion) : null)),
  }
}
