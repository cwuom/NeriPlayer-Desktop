// 登录表单里的服务器地址。模组拿到的和放行的必须是同一个地址

/** 没写协议时按 https 处理，账号密码不能悄悄走明文 */
export function modServerAddress(input: string): string {
  const address = input.trim()
  return !address || address.includes('://') ? address : `https://${address}`
}

const HOST = /^[a-z0-9_]([a-z0-9_-]{0,61}[a-z0-9_])?(\.[a-z0-9_]([a-z0-9_-]{0,61}[a-z0-9_])?)*$/
const PORTS: Record<string, string> = { 'https:': '443', 'http:': '80' }

/** 换成一条只放行该主机和端口的规则，写错时是 null */
export function modServerHost(address: string): string | null {
  let url: URL
  try {
    url = new URL(modServerAddress(address))
  } catch {
    return null
  }
  const port = url.port || PORTS[url.protocol]
  return port && url.protocol in PORTS && HOST.test(url.hostname) ? `${url.hostname}:${port}` : null
}
