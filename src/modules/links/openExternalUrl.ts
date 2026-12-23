import { invoke, isTauri } from '@tauri-apps/api/core'

/** 用默认浏览器打开外部链接，能打开哪些网站由后端限定。浏览器里预览界面时开新标签页 */
export async function openExternalUrl(url: string): Promise<void> {
  if (isTauri()) await invoke('open_external_url', { url })
  else window.open(url, '_blank', 'noopener')
}
