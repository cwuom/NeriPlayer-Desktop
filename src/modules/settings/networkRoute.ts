import { invoke } from '@tauri-apps/api/core'

/** 自定义代理类型；规则对齐 Android NetworkProxyEndpoint，后端 ProxyEndpoint 再校验一次 */
export type ProxyKind = 'http' | 'socks5'

export interface ProxyEndpoint {
  kind: ProxyKind
  /** ASCII 主机名或 IP，IPv6 不带方括号 */
  host: string
  port: number
  /** 写进设置的规范形式 */
  uri: string
}

/** 规范化后的设置值，空串表示关闭 */
export interface NetworkEndpoints {
  proxyEndpoint: string
  dohEndpoint: string
}

/** DoH 预设，与后端 DNS_PROVIDERS、Android DnsProvider 一致 */
export const DNS_PROVIDERS = [
  { title: 'Cloudflare', url: 'https://cloudflare-dns.com/dns-query' },
  { title: 'Google', url: 'https://dns.google/dns-query' },
  { title: 'AdGuard', url: 'https://dns.adguard-dns.com/dns-query' },
  { title: 'Quad9', url: 'https://dns.quad9.net/dns-query' },
] as const

const DOMAIN_LABEL = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/
const IPV4 = /^\d{1,3}(?:\.\d{1,3}){3}$/

/** 只接受 `http://` 或 `socks5://` 加主机和显式端口，不带账号、路径、查询和片段 */
export function parseProxyEndpoint(raw: string): ProxyEndpoint | null {
  const match = /^(http|socks5):\/\/(.*)$/i.exec(raw.trim())
  if (!match || /[@/?#]/.test(match[2])) return null
  const kind = match[1].toLowerCase() as ProxyKind
  const authority = match[2]
  let hostPart: string
  let portPart: string
  if (authority.startsWith('[')) {
    const end = authority.indexOf(']')
    if (end < 0 || authority[end + 1] !== ':') return null
    hostPart = authority.slice(0, end + 1)
    portPart = authority.slice(end + 2)
  } else {
    const colon = authority.lastIndexOf(':')
    if (colon < 0) return null
    hostPart = authority.slice(0, colon)
    portPart = authority.slice(colon + 1)
    if (hostPart.includes(':')) return null
  }
  const host = normalizeHost(hostPart)
  const port = parsePort(portPart)
  if (host === null || port === null) return null
  return { kind, host, port, uri: `${kind}://${host.includes(':') ? `[${host}]` : host}:${port}` }
}

/** 对话框字段拼成端点：国际化域名转 ASCII，IPv6 可带可不带方括号 */
export function proxyEndpointFromFields(kind: ProxyKind, host: string, port: string): string | null {
  const input = host.trim()
  const literal = input.startsWith('[') && input.endsWith(']') ? input.slice(1, -1) : input
  const authorityHost = literal.includes(':') ? `[${literal}]` : input
  return parseProxyEndpoint(`${kind}://${authorityHost}:${port}`)?.uri ?? null
}

function parsePort(value: string): number | null {
  if (!/^\d+$/.test(value)) return null
  const port = Number(value)
  return port >= 1 && port <= 65535 ? port : null
}

// 域名标签按 STD3 规则校验，与 Android 的 IDN.USE_STD3_ASCII_RULES 一致
function normalizeHost(value: string): string | null {
  if (!value) return null
  let hostname: string
  try {
    hostname = new URL(`http://${value}/`).hostname
  } catch {
    return null
  }
  if (hostname.startsWith('[')) return hostname.slice(1, -1)
  if (IPV4.test(hostname)) return hostname
  if (hostname.length > 253) return null
  return hostname.split('.').every(label => DOMAIN_LABEL.test(label)) ? hostname : null
}

/** 只接受不带账号和片段的 HTTPS 地址，返回规范化后的 URL */
export function parseDohEndpoint(value: string): string | null {
  const trimmed = value.trim()
  if (trimmed.includes('#')) return null
  let url: URL
  try {
    url = new URL(trimmed)
  } catch {
    return null
  }
  if (url.protocol !== 'https:' || !url.hostname || url.username || url.password) return null
  return url.href
}

/** 设置页摘要：预设显示名称，自定义显示主机名 */
export function dohEndpointLabel(value: string): string | null {
  const preset = DNS_PROVIDERS.find(provider => provider.url === value)
  if (preset) return preset.title
  const endpoint = parseDohEndpoint(value)
  return endpoint ? new URL(endpoint).hostname : null
}

/** 后端校验并立即重建网络客户端，返回规范化的值供写进设置 */
export function applyNetworkEndpoints(proxyEndpoint: string, dohEndpoint: string): Promise<NetworkEndpoints> {
  return invoke<NetworkEndpoints>('set_network_endpoints', { proxyEndpoint, dohEndpoint })
}
