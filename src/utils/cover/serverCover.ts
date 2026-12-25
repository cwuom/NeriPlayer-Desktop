// 音乐服务器的封面地址：`<地址>/rest/getCoverArt.view?id=…&size=600#neri-cover=v1:<账号摘要>`。
// 它不带凭据，可以随歌单保存和同步；显示时交给后端的 neri-cover 协议签名并缓存，界面拿不到签名地址
import { convertFileSrc } from '@tauri-apps/api/core'

const SERVER_COVER_SCHEME = 'neri-cover'
const SERVER_COVER_MARKER = /^https?:\/\/[^#]+#neri-cover=v1:[0-9a-f]{64}$/i

export function isServerCover(url?: string | null): boolean {
  return !!url && SERVER_COVER_MARKER.test(url.trim())
}

/** 模组给的图片地址，结尾写着归哪个模组管，后端据此核对联网名单并带上它要的请求头 */
const MOD_COVER_MARKER = /^https?:\/\/[^#]+#neri-mod=[a-z0-9][a-z0-9._-]*$/

/** 要由后端代取的封面，显示时都走 neri-cover 协议，地址原样保留 */
export function isBackendCover(url?: string | null): boolean {
  return isServerCover(url) || !!url && MOD_COVER_MARKER.test(url.trim())
}

/** 只在渲染时调用，结果不要存进曲目：协议地址各平台写法不同，离开本机就失效 */
export function serverCoverDisplayUrl(url: string): string {
  try {
    return convertFileSrc(url.trim(), SERVER_COVER_SCHEME)
  } catch {
    // 不在 Tauri 里（浏览器预览）时没有这个协议
    return ''
  }
}
