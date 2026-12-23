import { afterEach, describe, expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({ convert: (path: string, scheme?: string) => `${scheme}://localhost/${encodeURIComponent(path)}` }))
vi.mock('@tauri-apps/api/core', () => ({ convertFileSrc: (path: string, scheme?: string) => mocks.convert(path, scheme) }))

const { isServerCover, serverCoverDisplayUrl } = await import('../serverCover')
const COVER = `https://music.test/rest/getCoverArt.view?id=al-1&size=600#neri-cover=v1:${'a'.repeat(64)}`

describe('server covers', () => {
  const convert = mocks.convert
  afterEach(() => { mocks.convert = convert })

  it('recognises only marked addresses', () => {
    expect(isServerCover(COVER)).toBe(true)
    expect(isServerCover(` ${COVER} `)).toBe(true)
    expect(isServerCover(COVER.split('#')[0])).toBe(false)
    expect(isServerCover(`${COVER}0`)).toBe(false)
    expect(isServerCover(null)).toBe(false)
  })

  it('goes through the backend protocol so the page never sees a signed address', () => {
    expect(serverCoverDisplayUrl(COVER)).toBe(`neri-cover://localhost/${encodeURIComponent(COVER)}`)
    mocks.convert = () => { throw new Error('not in Tauri') }
    expect(serverCoverDisplayUrl(COVER)).toBe('')
  })
})
