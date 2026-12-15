/**
 * 音效页的版面偏好：简易/专业调节、10 段均衡器是否收起。
 *
 * 设置页按分组挂载，离开音效页组件就被卸载，这些状态原来每次进来都回到默认（简易、展开）。
 * 它们只关乎这台设备上怎么看，不进设置文件、不参与配置导出与同步，存在 localStorage 里。
 */

export type AudioEffectsEditorMode = 'simple' | 'advanced'

export interface AudioEffectsEditorLayout {
  mode: AudioEffectsEditorMode
  graphicEqCollapsed: boolean
}

export const AUDIO_EFFECTS_EDITOR_LAYOUT_KEY = 'neri:audio-effects-editor'

export const DEFAULT_AUDIO_EFFECTS_EDITOR_LAYOUT: Readonly<AudioEffectsEditorLayout> = Object.freeze({
  mode: 'simple',
  graphicEqCollapsed: false,
})

type LayoutStorage = Pick<Storage, 'getItem' | 'setItem'>

function defaultStorage(): LayoutStorage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage
  } catch {
    // 隐私模式等情况下访问 localStorage 本身就会抛错
    return null
  }
}

export function normalizeAudioEffectsEditorLayout(value: unknown): AudioEffectsEditorLayout {
  const input = value !== null && typeof value === 'object' ? value as Record<string, unknown> : {}
  return {
    mode: input.mode === 'advanced' ? 'advanced' : 'simple',
    graphicEqCollapsed: input.graphicEqCollapsed === true,
  }
}

export function loadAudioEffectsEditorLayout(storage: LayoutStorage | null = defaultStorage()): AudioEffectsEditorLayout {
  try {
    const raw = storage?.getItem(AUDIO_EFFECTS_EDITOR_LAYOUT_KEY)
    return normalizeAudioEffectsEditorLayout(raw ? JSON.parse(raw) : undefined)
  } catch {
    return { ...DEFAULT_AUDIO_EFFECTS_EDITOR_LAYOUT }
  }
}

export function saveAudioEffectsEditorLayout(layout: AudioEffectsEditorLayout,
  storage: LayoutStorage | null = defaultStorage()): void {
  try {
    storage?.setItem(AUDIO_EFFECTS_EDITOR_LAYOUT_KEY, JSON.stringify(normalizeAudioEffectsEditorLayout(layout)))
  } catch {
    // 存储写满或被禁用时只是记不住版面，不影响音效本身
  }
}
