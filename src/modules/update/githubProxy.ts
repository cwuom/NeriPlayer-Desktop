// GitHub 代理：连不上 GitHub 时，由第三方代为获取应用更新。代理地址加在完整的 GitHub 链接前面

/** 没填自定义地址时依次尝试的代理。都由第三方运营，界面要把域名写给用户看 */
export const BUILT_IN_PROXIES: readonly string[] = ['https://gh-proxy.com/', 'https://gh-proxy.org/']

const HTTPS = 'https://'

export interface GitHubProxyChoice {
  enabled: boolean
  /** 自定义代理地址，空串为自动选择 */
  address: string
}

function parseUrl(text: string): URL | null {
  try {
    return new URL(text)
  } catch {
    return null
  }
}

function isGitHub(host: string): boolean {
  return host === 'github.com' || host.endsWith('.github.com')
}

/** 账号、查询和片段都会混进后面的 GitHub 链接 */
function hasExtras(url: URL): boolean {
  return !!(url.username || url.password || url.search || url.hash)
}

/** 只写了域名时补上 https；粘贴的是“代理地址 + GitHub 链接”时只留代理那一段 */
function proxyPart(input: string): string {
  const text = input.trim()
  const address = /^[a-z][a-z\d+.-]*:\/\//i.test(text) ? text : `${HTTPS}${text}`
  const link = address.slice(HTTPS.length).search(/https?:\/\//i)
  return link < 0 ? address : address.slice(0, HTTPS.length + link)
}

/** 把用户填的地址整理成 `https://域名/路径/`；不能用时返回 null */
export function parseProxyAddress(input: string): string | null {
  const url = parseUrl(proxyPart(input))
  if (url?.protocol !== 'https:' || !url.hostname.includes('.') || isGitHub(url.hostname) || hasExtras(url)) return null
  return `${url.origin}${url.pathname.replace(/\/?$/, '/')}`
}

/** 开启后会用到的代理：填了自定义地址就只用它 */
export function chosenProxies(address: string): readonly string[] {
  return address ? [address] : BUILT_IN_PROXIES
}

/** 现在允许连接的代理；没开启时一个也没有 */
export function allowedProxies(choice: GitHubProxyChoice): string[] {
  return choice.enabled ? [...chosenProxies(choice.address)] : []
}

export function proxyHosts(proxies: readonly string[]): string[] {
  return proxies.map(proxy => new URL(proxy).host)
}
