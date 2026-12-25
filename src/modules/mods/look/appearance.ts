// 所有模组合在一起是什么样子，和手机端 ModAppearance 的规则一样
import type {
  InstalledMod, ModBackground, ModCoverMotion, ModEffect, ModIcon, ModLook, ModPermissionId, ModTheme,
} from '../types'
import { isActiveOn } from './dates'
import { modLanguages } from './languages'

export const SLOT_OVERLAY = 'player.overlay'
export const SLOT_BACKDROP = 'player.backdrop'
export const SLOT_COVER = 'player.cover'
export const SLOT_BACKGROUND = 'player.background'
/** 每层都要多画一遍整页，再多就会明显掉帧 */
export const MAX_LAYERS = 3

export interface OwnedEffect {
  modId: string
  modName: string
  id: string
  effect: ModEffect
  /** 着色器换了内容就是新的效果，之前因为出错被停掉的不再算数 */
  key: string
}

export interface OwnedBackground {
  modId: string
  background: ModBackground
  /** 自己画的背景，只调内置背景时是 null */
  shader: OwnedEffect | null
}

export type ModTexts = Record<string, Record<string, string>>

export interface ModAppearance {
  background: OwnedBackground | null
  /** 盖在播放页上的和衬在内容后面的，按先后排列，合起来不超过 MAX_LAYERS 层 */
  layers: readonly OwnedEffect[]
  cover: OwnedEffect | null
  texts: ModTexts
  icons: Readonly<Record<string, ModIcon>>
  theme: ModTheme | null
  coverMotion: ModCoverMotion | null
}

export const PLAIN_LOOK: ModAppearance = Object.freeze({
  background: null, layers: [], cover: null, texts: {}, icons: {}, theme: null, coverMotion: null,
})

/** 短而稳定的指纹，只用来认出内容变没变 */
export function fingerprint(text: string): string {
  let hash = 0x811c9dc5
  for (let index = 0; index < text.length; index++) hash = Math.imul(hash ^ text.charCodeAt(index), 0x01000193)
  return (hash >>> 0).toString(36)
}

const owned = (mod: InstalledMod, id: string, effect: ModEffect): OwnedEffect => ({
  modId: mod.manifest.id, modName: mod.manifest.name, id, effect,
  key: `${mod.manifest.id}/${id}/${fingerprint(effect.shader)}`,
})

function ownedBackground(mod: InstalledMod, background: ModBackground): OwnedBackground {
  const { shader, uniforms } = background
  return {
    modId: mod.manifest.id,
    background,
    shader: shader ? owned(mod, 'background', { shader, uniforms, slot: SLOT_BACKGROUND, alpha: 1 }) : null,
  }
}

const HEX = /^#?[0-9a-f]{6}$/i

interface Layer {
  background: OwnedBackground | null
  effects: OwnedEffect[]
  texts: ModTexts
  icons: Record<string, ModIcon>
  theme: ModTheme | null
  coverMotion: ModCoverMotion | null
}

/** 没有权限的部分当作没有写 */
function layerOf(mod: InstalledMod, look: ModLook): Layer {
  const pick = <T, E>(permission: ModPermissionId, value: T, empty: E): T | E =>
    (mod.allowed.includes(permission) ? value : empty)
  const theme = pick('ui.theme', look.theme, null)
  const effects = Object.entries(look.effects).map(([id, effect]) => owned(mod, id, effect))
  return {
    background: pick('ui.background', look.background && ownedBackground(mod, look.background), null),
    effects: pick('ui.effect', effects, []),
    texts: pick('ui.text', look.texts, {}),
    icons: pick('ui.icon', look.icons, {}),
    theme: theme && HEX.test(theme.color) ? theme : null,
    coverMotion: pick('ui.effect', look.coverMotion, null),
  }
}

/** 一个模组的外观分成几层，当天生效的排在平时的前面 */
function layersOf(mod: InstalledMod, today: string): Layer[] {
  const { ui } = mod.contributions
  return [...ui.schedule.filter(look => isActiveOn(look.dates, today)), ui].map(look => layerOf(mod, look))
}

const firstOf = <T>(layers: readonly Layer[], read: (layer: Layer) => T | null): T | null => {
  for (const layer of layers) {
    const value = read(layer)
    if (value) return value
  }
  return null
}

/** 排在前面的说了算 */
function mergeTexts(layers: readonly Layer[]): ModTexts {
  const merged: ModTexts = {}
  for (const { texts } of layers) {
    for (const [language, entries] of Object.entries(texts)) merged[language] = { ...entries, ...merged[language] }
  }
  return merged
}

/** 自带的着色器被停掉以后退回内置背景，速度、颜色这些参数继续有效 */
function usableBackground(background: OwnedBackground | null, stopped: ReadonlySet<string>): OwnedBackground | null {
  if (!background?.shader || !stopped.has(background.shader.key)) return background
  return { modId: background.modId, background: { ...background.background, shader: null }, shader: null }
}

/** 几个模组改同一处时，最后打开的生效。`today` 写成 yyyy-MM-dd */
export function appearanceOf(mods: readonly InstalledMod[], stopped: ReadonlySet<string>, today: string): ModAppearance {
  const running = mods.filter(mod => mod.running)
  if (!running.length) return PLAIN_LOOK
  const layers = running.sort((a, b) => b.activatedAt - a.activatedAt).flatMap(mod => layersOf(mod, today))
  const effects = layers.flatMap(layer => layer.effects).filter(effect => !stopped.has(effect.key))
  return {
    background: usableBackground(firstOf(layers, layer => layer.background), stopped),
    layers: effects.filter(({ effect }) => effect.slot === SLOT_OVERLAY || effect.slot === SLOT_BACKDROP).slice(0, MAX_LAYERS),
    cover: effects.find(({ effect }) => effect.slot === SLOT_COVER) ?? null,
    texts: mergeTexts(layers),
    icons: Object.assign({}, ...layers.map(layer => layer.icons).reverse()),
    theme: firstOf(layers, layer => layer.theme),
    coverMotion: firstOf(layers, layer => layer.coverMotion),
  }
}

/** 当前语言用哪些文字。`*` 写明了是给所有语言的，所以排在借用的英文前面 */
export function textsFor(texts: ModTexts, language: string): Record<string, string> {
  const names = modLanguages(language)
  const isBorrowed = (tag: string): boolean => tag === 'en' && !language.startsWith('en')
  const order = [...names.filter(isBorrowed), '*', ...names.filter(tag => !isBorrowed(tag)).reverse()]
  return Object.assign({}, ...order.map(tag => texts[tag] ?? {}))
}

/** 有没有哪个开着的模组按日期换外观，有才需要盯着零点 */
export const hasSchedule = (mods: readonly InstalledMod[]): boolean =>
  mods.some(mod => mod.running && mod.contributions.ui.schedule.length > 0)
