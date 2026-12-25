import { describe, expect, it } from 'vitest'
import { markModCover, modMayVisit, modPicture, ruleCovers } from '../network'
import { modOf } from './fixtures'

const anywhere = modOf({ allowed: ['network'], hosts: ['*'] })
const atHome = modOf({ allowed: ['network', 'network.lan'], hosts: ['*'] })

describe('where a mod may take pictures from', () => {
  it('keeps to the sites it declared', () => {
    expect(ruleCovers('*', 'a.com', '443')).toBe(true)
    expect(ruleCovers('*.a.com', 'img.a.com', '443')).toBe(true)
    expect(ruleCovers('*.a.com', 'a.com', '443')).toBe(false)
    expect(ruleCovers('a.com:8443', 'a.com', '443')).toBe(false)
    expect(ruleCovers(' A.com:8443 ', 'a.com', '8443')).toBe(true)
  })

  it('refuses what is not a web address, and everything without the permission', () => {
    for (const address of ['nonsense', 'file:///etc/passwd', 'data:image/png;base64,x']) expect(modMayVisit(anywhere, address)).toBe(false)
    expect(modMayVisit(modOf({ hosts: ['*'] }), 'https://a.com/1.jpg')).toBe(false)
    expect(modMayVisit(anywhere, 'http://a.com./1.jpg')).toBe(true)
    expect(modMayVisit(modOf({ allowed: ['network'], over: { serverHosts: ['music.home:4533'] } }), 'http://music.home:4533/1.jpg')).toBe(true)
  })

  it.each([
    'localhost', 'nas.local', '0.0.0.0', '10.1.2.3', '127.0.0.1', '239.1.1.1', '255.255.255.255', '169.254.1.1',
    '192.168.0.2', '172.16.0.1', '172.31.0.1', '100.64.0.1', '[::1]', '[::]', '[fd00::1]', '[fe80::1]', '[::ffff:10.0.0.1]',
  ])('needs another permission for %s', (host) => {
    expect(modMayVisit(anywhere, `http://${host}/1.jpg`)).toBe(false)
    expect(modMayVisit(atHome, `http://${host}/1.jpg`)).toBe(true)
  })

  it.each(['8.8.8.8', '172.32.0.1', '100.63.0.1', '192.169.0.1', '[2606:4700::1111]'])('takes %s for the internet', (host) => {
    expect(modMayVisit(anywhere, `https://${host}/1.jpg`)).toBe(true)
  })

  it('marks a cover with the mod it belongs to', () => {
    expect(markModCover('https://a.com/1.jpg#x', 'com.a')).toBe('https://a.com/1.jpg#neri-mod=com.a')
    expect(modPicture(anywhere, 'https://a.com/1.jpg')).toBe('https://a.com/1.jpg#neri-mod=com.example.test')
    expect(modPicture(anywhere, 7)).toBe('')
  })
})
