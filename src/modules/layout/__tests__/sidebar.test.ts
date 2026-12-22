import { describe, expect, it } from 'vitest'
import {
  clampSidebarWidth, readPlaylistsFolded, readSidebarCollapsed, readSidebarWidth, SIDEBAR_DEFAULT_WIDTH,
  SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, writePlaylistsFolded, writeSidebarCollapsed, writeSidebarWidth,
} from '@/modules/layout/sidebar'

function memory() {
  const values = new Map<string, string>()
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value) },
  }
}

describe('sidebar collapse preference', () => {
  it('defaults to expanded', () => {
    expect(readSidebarCollapsed(memory())).toBe(false)
  })

  it('round-trips the collapsed flag', () => {
    const storage = memory()
    writeSidebarCollapsed(true, storage)
    expect(readSidebarCollapsed(storage)).toBe(true)
    writeSidebarCollapsed(false, storage)
    expect(readSidebarCollapsed(storage)).toBe(false)
  })

  it('remembers folded playlists separately from the sidebar itself', () => {
    const storage = memory()
    expect(readPlaylistsFolded(storage)).toBe(false)
    writePlaylistsFolded(true, storage)
    expect(readPlaylistsFolded(storage)).toBe(true)
    expect(readSidebarCollapsed(storage)).toBe(false)
  })

  it('treats unavailable storage as expanded and ignores write failures', () => {
    const broken = {
      getItem: () => { throw new Error('denied') },
      setItem: () => { throw new Error('denied') },
    }
    expect(readSidebarCollapsed(broken)).toBe(false)
    expect(() => writeSidebarCollapsed(true, broken)).not.toThrow()
  })
})

describe('sidebar width preference', () => {
  it('round-trips a dragged width and keeps it inside the usable range', () => {
    const storage = memory()
    expect(readSidebarWidth(storage)).toBe(SIDEBAR_DEFAULT_WIDTH)
    writeSidebarWidth(260.4, storage)
    expect(readSidebarWidth(storage)).toBe(260)
    writeSidebarWidth(9999, storage)
    expect(readSidebarWidth(storage)).toBe(SIDEBAR_MAX_WIDTH)
    expect(clampSidebarWidth(10)).toBe(SIDEBAR_MIN_WIDTH)
  })

  it('falls back to the default for damaged or unavailable storage', () => {
    expect(readSidebarWidth({ getItem: () => 'wide' })).toBe(SIDEBAR_DEFAULT_WIDTH)
    expect(readSidebarWidth({ getItem: () => { throw new Error('denied') } })).toBe(SIDEBAR_DEFAULT_WIDTH)
    expect(() => writeSidebarWidth(200, { setItem: () => { throw new Error('denied') } })).not.toThrow()
  })
})
