import { describe, expect, it } from 'vitest'
import { readSettingsUiState, resolveSettingsSection, SETTINGS_SECTION_IDS } from '@/components/settings/useSettingsSections'

function storage(value: string | null) {
  return { getItem: () => value }
}

describe('readSettingsUiState', () => {
  it('restores a saved state that points at a known section', () => {
    const saved = { activeSection: 'lyrics', expandedSections: ['about'], scrollPositions: { lyrics: 120 } }
    expect(readSettingsUiState(storage(JSON.stringify(saved)))).toEqual(saved)
  })

  it('discards states whose active section no longer exists', () => {
    expect(readSettingsUiState(storage(JSON.stringify({ activeSection: 'personal', expandedSections: ['x'] })))).toEqual({})
    expect(readSettingsUiState(storage(JSON.stringify({ expandedSections: ['x'] })))).toEqual({})
  })

  it('opens the new home of sections that were merged', () => {
    for (const [old, section] of [['language', 'general'], ['background', 'appearance'], ['playback_sources', 'quality'], ['motion', 'performance']]) {
      expect(readSettingsUiState(storage(JSON.stringify({ activeSection: old }))).activeSection).toBe(section)
    }
    for (const id of SETTINGS_SECTION_IDS) expect(resolveSettingsSection(id)).toBe(id)
    expect(resolveSettingsSection('constructor')).toBeNull()
    expect(resolveSettingsSection(undefined)).toBeNull()
  })

  it('lists accounts and sync before everything else', () => {
    expect(SETTINGS_SECTION_IDS.slice(0, 4)).toEqual(['accounts', 'backup', 'listen_together', 'general'])
  })

  it('falls back to defaults for missing, corrupt or unreadable storage', () => {
    expect(readSettingsUiState(storage(null))).toEqual({})
    expect(readSettingsUiState(storage('{oops'))).toEqual({})
    expect(readSettingsUiState(storage('null'))).toEqual({})
    expect(readSettingsUiState({ getItem: () => { throw new DOMException('blocked', 'SecurityError') } })).toEqual({})
  })
})
