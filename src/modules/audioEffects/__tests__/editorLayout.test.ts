import { describe, expect, it } from 'vitest'
import {
  AUDIO_EFFECTS_EDITOR_LAYOUT_KEY, loadAudioEffectsEditorLayout, normalizeAudioEffectsEditorLayout, saveAudioEffectsEditorLayout,
} from '../editorLayout'

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial))
  return {
    data,
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => { data.set(key, value) },
  }
}

describe('audio effects editor layout', () => {
  it('starts in simple mode with the graphic EQ open', () => {
    expect(loadAudioEffectsEditorLayout(memoryStorage())).toEqual({ mode: 'simple', graphicEqCollapsed: false })
    expect(loadAudioEffectsEditorLayout(null)).toEqual({ mode: 'simple', graphicEqCollapsed: false })
  })

  it('remembers the mode and the folded graphic EQ between visits', () => {
    const storage = memoryStorage()
    saveAudioEffectsEditorLayout({ mode: 'advanced', graphicEqCollapsed: true }, storage)
    expect(JSON.parse(storage.data.get(AUDIO_EFFECTS_EDITOR_LAYOUT_KEY)!)).toEqual({ mode: 'advanced', graphicEqCollapsed: true })
    expect(loadAudioEffectsEditorLayout(storage)).toEqual({ mode: 'advanced', graphicEqCollapsed: true })
  })

  it('ignores damaged or foreign values', () => {
    expect(loadAudioEffectsEditorLayout(memoryStorage({ [AUDIO_EFFECTS_EDITOR_LAYOUT_KEY]: '{not json' })))
      .toEqual({ mode: 'simple', graphicEqCollapsed: false })
    expect(normalizeAudioEffectsEditorLayout({ mode: 'expert', graphicEqCollapsed: 'yes' }))
      .toEqual({ mode: 'simple', graphicEqCollapsed: false })
    expect(normalizeAudioEffectsEditorLayout(null)).toEqual({ mode: 'simple', graphicEqCollapsed: false })
  })

  it('keeps working when storage refuses access', () => {
    const broken = {
      getItem: () => { throw new Error('SecurityError') },
      setItem: () => { throw new Error('QuotaExceededError') },
    }
    expect(loadAudioEffectsEditorLayout(broken)).toEqual({ mode: 'simple', graphicEqCollapsed: false })
    expect(() => saveAudioEffectsEditorLayout({ mode: 'advanced', graphicEqCollapsed: true }, broken)).not.toThrow()
  })
})
