import { beforeEach, describe, expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(async (..._args: unknown[]): Promise<unknown> => ({ proxyEndpoint: '', dohEndpoint: '' })),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))

import {
  applyNetworkEndpoints,
  DNS_PROVIDERS,
  dohEndpointLabel,
  formatProxyUri,
  parseDohEndpoint,
  parseProxyEndpoint,
  proxyEndpointFromFields,
  splitAuthority,
} from '@/modules/settings/networkRoute'

// 用例移植自 Android DynamicProxySelectorTest / NetworkDnsTest
describe('custom proxy endpoints', () => {
  it('keeps explicit HTTP and SOCKS endpoints in their canonical form', () => {
    for (const value of ['http://proxy.local:8080', 'socks5://[::1]:1080']) {
      expect(parseProxyEndpoint(value)?.uri).toBe(value)
    }
    expect(parseProxyEndpoint(' SOCKS5://Proxy.Example:1080 ')).toEqual({
      kind: 'socks5', host: 'proxy.example', port: 1080, uri: 'socks5://proxy.example:1080',
    })
  })

  it('accepts international domain names and literal addresses in the dialog fields', () => {
    expect(proxyEndpointFromFields('http', ' 代理.example ', '1')).toBe('http://xn--mnq481g.example:1')
    expect(proxyEndpointFromFields('http', '127.0.0.1', '65535')).toBe('http://127.0.0.1:65535')
    for (const host of ['2001:db8::1', '[2001:db8::1]']) {
      expect(proxyEndpointFromFields('socks5', host, '1080')).toBe('socks5://[2001:db8::1]:1080')
    }
  })

  it('rejects malformed hosts and out of range ports in the dialog fields', () => {
    for (const host of [
      '', 'bad host', 'a..example', 'user@host', 'host/path', 'host:8080', '[2001:db8:::1]',
      'proxy.example\\ignored',
    ]) {
      expect(proxyEndpointFromFields('http', host, '8080'), host).toBeNull()
    }
    for (const port of ['', 'abc', '-1', '0', '65536']) {
      expect(proxyEndpointFromFields('socks5', 'proxy.example', port), port).toBeNull()
    }
  })

  it('does not treat invalid ports, paths or credentials as proxy endpoints', () => {
    for (const value of [
      'http://host', 'http://host:0', 'socks5://host:65536', 'http://host:99/path',
      'http://user@proxy:80', 'https://host:443', 'http://host:99?q=x', 'http://proxy.example\\ignored:8080',
    ]) {
      expect(parseProxyEndpoint(value), value).toBeNull()
    }
  })

  it('rejects IPv6 literals without closing brackets, explicit ports or brackets', () => {
    for (const value of ['socks5://[::1', 'socks5://[::1]1080', 'socks5://[::1]', 'http://::1:8080']) {
      expect(parseProxyEndpoint(value), value).toBeNull()
    }
  })

  it('splits the authority at the port separator outside IPv6 brackets', () => {
    expect(splitAuthority('proxy.example:8080')).toEqual({ hostPart: 'proxy.example', portPart: '8080' })
    expect(splitAuthority('[2001:db8::1]:1080')).toEqual({ hostPart: '[2001:db8::1]', portPart: '1080' })
    expect(splitAuthority('proxy.example:')).toEqual({ hostPart: 'proxy.example', portPart: '' })
    for (const authority of ['proxy.example', '2001:db8::1:1080', '[2001:db8::1', '[2001:db8::1]', '[::1]x1080']) {
      expect(splitAuthority(authority), authority).toBeNull()
    }
  })

  it('formats canonical proxy URIs and brackets IPv6 hosts again', () => {
    expect(formatProxyUri('http', 'proxy.example', 8080)).toBe('http://proxy.example:8080')
    expect(formatProxyUri('socks5', '127.0.0.1', 1080)).toBe('socks5://127.0.0.1:1080')
    expect(formatProxyUri('socks5', '2001:db8::1', 1080)).toBe('socks5://[2001:db8::1]:1080')
  })
})

describe('DNS over HTTPS endpoints', () => {
  it('accepts only HTTPS resolvers without embedded credentials or fragments', () => {
    for (const value of [
      'http://resolver.example', 'https://user@resolver.example/dns-query', 'invalid',
      'https://resolver.example/dns-query#extra',
    ]) {
      expect(parseDohEndpoint(value), value).toBeNull()
    }
    for (const provider of DNS_PROVIDERS) expect(parseDohEndpoint(provider.url)).toBe(provider.url)
    expect(parseDohEndpoint(' https://resolver.example ')).toBe('https://resolver.example/')
  })

  it('summarizes presets by name and custom resolvers by host', () => {
    expect(dohEndpointLabel('https://dns.google/dns-query')).toBe('Google')
    expect(dohEndpointLabel('https://doh.example.net/abc123')).toBe('doh.example.net')
    expect(dohEndpointLabel('')).toBeNull()
  })
})

describe('network endpoint IPC', () => {
  beforeEach(() => mocks.invoke.mockClear())

  it('sends both endpoints to the registered backend command', async () => {
    await applyNetworkEndpoints('socks5://127.0.0.1:1080', '')
    expect(mocks.invoke.mock.calls).toEqual([
      ['set_network_endpoints', { proxyEndpoint: 'socks5://127.0.0.1:1080', dohEndpoint: '' }],
    ])
  })
})
