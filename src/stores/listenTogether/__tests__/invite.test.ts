import { describe, expect, it } from 'vitest'
import { parseLtInvite } from '@/stores/listenTogether/protocol'

const LINK = 'neriplayer://listen-together/join?roomId=ABC234&secret=0123456789abcdef0123456789abcdef'

describe('parseLtInvite', () => {
  it.each([
    ['alone', LINK],
    ['after text', `来听歌：${LINK}`],
    ['on its own line', `Join me\n${LINK}\nbye`],
    ['in brackets', `(${LINK} )`],
  ])('returns only the link when it stands %s', (_, text) => {
    expect(parseLtInvite(text)).toMatchObject({ roomId: 'ABC234', link: LINK })
  })

  it('accepts links made by a debug build', () => {
    const link = LINK.replace('neriplayer:', 'neriplayer-debug:')
    expect(parseLtInvite(`x ${link}`)?.link).toBe(link)
  })

  it.each(['x', '9', '+', '.', '-'])('ignores a longer scheme ending in the same name (%s)', (prefix) => {
    expect(parseLtInvite(`${prefix}${LINK}`)).toBeNull()
  })
})
