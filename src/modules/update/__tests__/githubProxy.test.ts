import { describe, expect, it } from 'vitest'
import { allowedProxies, BUILT_IN_PROXIES, chosenProxies, parseProxyAddress, proxyHosts } from '@/modules/update/githubProxy'

describe('GitHub proxy addresses', () => {
  it('tidies up what people type or paste', () => {
    const accepted: Record<string, string> = {
      'https://proxy.example.com/': 'https://proxy.example.com/',
      '  https://proxy.example.com  ': 'https://proxy.example.com/',
      'proxy.example.com': 'https://proxy.example.com/',
      'HTTPS://Proxy.Example.com/gh': 'https://proxy.example.com/gh/',
      'https://proxy.example.com:8443/gh/': 'https://proxy.example.com:8443/gh/',
      // 从别处复制来的整条链接
      'https://proxy.example.com/https://github.com/cwuom/NeriPlayer': 'https://proxy.example.com/',
      'proxy.example.com/gh/https://github.com/a/b?c=d#e': 'https://proxy.example.com/gh/',
    }
    for (const [typed, expected] of Object.entries(accepted)) expect(parseProxyAddress(typed), typed).toBe(expected)
  })

  it('refuses addresses that are not an https prefix in front of GitHub links', () => {
    const refused = [
      '', '   ', 'https://', 'http://proxy.example.com/', 'ftp://proxy.example.com/', 'javascript://proxy.example.com/',
      'localhost', 'https://proxy/', 'not a link',
      'https://name:secret@proxy.example.com/', 'https://name@proxy.example.com/',
      'https://proxy.example.com/?url=', 'https://proxy.example.com/#x',
      'https://github.com/', 'https://api.github.com/', 'https://GitHub.com/cwuom',
    ]
    for (const typed of refused) expect(parseProxyAddress(typed), typed).toBeNull()
  })

  it('allows no address at all while the proxy is off', () => {
    expect(allowedProxies({ enabled: false, address: '' })).toEqual([])
    expect(allowedProxies({ enabled: false, address: 'https://proxy.example.com/' })).toEqual([])
  })

  it('uses only the custom address once there is one', () => {
    expect(allowedProxies({ enabled: true, address: '' })).toEqual(['https://gh-proxy.com/', 'https://gh-proxy.org/'])
    expect(allowedProxies({ enabled: true, address: 'https://proxy.example.com/gh/' })).toEqual(['https://proxy.example.com/gh/'])
  })

  it('names the hosts people are asked about', () => {
    expect(proxyHosts(chosenProxies(''))).toEqual(['gh-proxy.com', 'gh-proxy.org'])
    expect(proxyHosts(chosenProxies('https://proxy.example.com:8443/gh/'))).toEqual(['proxy.example.com:8443'])
  })

  it('ships built-in addresses in the form the backend accepts', () => {
    for (const address of BUILT_IN_PROXIES) expect(parseProxyAddress(address)).toBe(address)
  })
})
