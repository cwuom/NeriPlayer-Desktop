import { beforeEach, describe, expect, it, vi } from 'vitest'

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(async (..._args: unknown[]): Promise<unknown> => ({ proxyEndpoint: '', dohEndpoint: '' })),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke }))

import {
  applyNetworkEndpoints,
  DNS_PROVIDERS,
  dohEndpointLabel,
  parseDohEndpoint,
  parseProxyEndpoint,
  proxyEndpointFromFields,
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
    for (const host of ['', 'bad host', 'a..example', 'user@host', 'host/path', 'host:8080', '[2001:db8:::1]']) {
      expect(proxyEndpointFromFields('http', host, '8080'), host).toBeNull()
    }
    for (const port of ['', 'abc', '-1', '0', '65536']) {
      expect(proxyEndpointFromFields('socks5', 'proxy.example', port), port).toBeNull()
    }
  })

  it('does not treat invalid ports, paths or credentials as proxy endpoints', () => {
    for (const value of [
      'http://host', 'http://host:0', 'socks5://host:65536', 'http://host:99/path',
      'http://user@proxy:80', 'https://host:443', 'http://host:99?q=x',
    ]) {
      expect(parseProxyEndpoint(value), value).toBeNull()
    }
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
