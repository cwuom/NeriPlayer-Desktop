import { afterEach, describe, expect, it, vi } from 'vitest'
import { DECLINED, ModFailure, toModFailure } from '../failure'
import { registerModOperations, runModOperation, whileAsked } from '../host'
import { markModCover, modMayVisit, modPicture } from '../network'
import { modMediaUriOf, modSongRefOf, modTrackId } from '../songRef'
import { modOf } from './fixtures'

const ask = () => ({ modId: 'a.b', modName: 'A', signal: new AbortController().signal })

describe('song identity', () => {
  it('matches the reference the phone writes', () => {
    const id = modTrackId('com.example.my_mod', '歌 / 1?&:{}')
    expect(id).toBe('mod:v1:com.example.my_mod:5q2MIC8gMT8mOnt9')
    expect(modSongRefOf({ id: id! })).toEqual({ modId: 'com.example.my_mod', songId: '歌 / 1?&:{}' })
    expect(modMediaUriOf({ id: id! })).toBe('neri-mod://com.example.my_mod/song/5q2MIC8gMT8mOnt9')
    expect(modTrackId('com.example', '')).toBeNull()
    expect(modSongRefOf({ id: 'mod:v1:com.example:%%%' })).toBeNull()
  })
})

describe('addresses a mod may use', () => {
  const mod = modOf({ allowed: ['network'], hosts: ['a.example', '*.b.example', 'c.example:8443', '192.168.1.2'] })

  it.each([
    ['https://a.example/x', true], ['http://a.example/x', true], ['https://x.a.example/', false],
    ['https://img.b.example/1.jpg', true], ['https://b.example/', false],
    ['https://c.example:8443/', true], ['https://c.example/', false],
    ['http://192.168.1.2/', false], ['file:///etc/hosts', false], ['not an address', false],
  ])('%s', (address, allowed) => expect(modMayVisit(mod, address)).toBe(allowed))

  it('needs the local network permission for a device at home', () => {
    const home = modOf({ allowed: ['network', 'network.lan'], hosts: ['*'] })
    expect(modMayVisit(home, 'http://192.168.1.2/')).toBe(true)
    const outside = modOf({ allowed: ['network'], hosts: ['*'] })
    for (const host of ['127.0.0.1', '10.0.0.1', '172.20.0.1', '100.64.0.1', 'localhost', 'nas.local', '[::1]', '[fd00::1]']) {
      expect(modMayVisit(outside, `http://${host}/`)).toBe(false)
    }
    expect(modMayVisit(outside, 'http://198.18.0.1/')).toBe(true)
  })

  it('marks covers with their owner', () => {
    expect(markModCover('https://a.example/1.jpg#x', 'a.b')).toBe('https://a.example/1.jpg#neri-mod=a.b')
    expect(modPicture(mod, 'https://other.example/1.jpg')).toBe('')
  })
})

describe('requests of a mod', () => {
  let stop = () => {}
  afterEach(() => stop())

  it('answers with what the operation returned', async () => {
    stop = registerModOperations({ 'test.sum': ({ a, b }) => Number(a) + Number(b), 'test.none': () => undefined })
    await expect(runModOperation('test.sum', { a: 1, b: 2 }, ask())).resolves.toBe(3)
    await expect(runModOperation('test.none', null, ask())).resolves.toBeNull()
    await expect(runModOperation('test.missing', null, ask())).rejects.toThrow('not available')
    stop()
    await expect(runModOperation('test.sum', {}, ask())).rejects.toBeInstanceOf(ModFailure)
  })

  it('counts as declined once the mod stops waiting', async () => {
    const controller = new AbortController()
    const waiting = whileAsked(controller.signal, new Promise<void>(() => {}))
    controller.abort()
    await expect(waiting).rejects.toMatchObject({ code: DECLINED })
    await expect(whileAsked(controller.signal, Promise.resolve(1))).rejects.toMatchObject({ code: DECLINED })
  })

  it('reads the failures of the back end', () => {
    vi.spyOn(console, 'warn')
    expect(toModFailure({ message: 'no', code: 'denied:network' })).toMatchObject({ message: 'no', code: 'denied:network' })
    expect(toModFailure('broken')).toMatchObject({ message: 'broken', code: null })
  })
})
