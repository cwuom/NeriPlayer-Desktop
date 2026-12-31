// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, type App } from 'vue'
import BilibiliCoverImage from '../BilibiliCoverImage.vue'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(),
  convertFileSrc: (path: string, protocol: string) => `${protocol}://localhost/${encodeURIComponent(path)}`,
}))

let app: App | null = null

async function imageSource(src: string, thumbnail?: readonly [number, number]) {
  app = createApp(() => h(BilibiliCoverImage, { src, thumbnail }))
  app.mount(document.body.appendChild(document.createElement('div')))
  await nextTick()
  return document.querySelector('img')!.getAttribute('src')
}

afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

describe('cover thumbnail sizing', () => {
  it('requests display-sized NetEase artwork even when the source asks for a larger image', async () => {
    const src = await imageSource('https://p4.music.126.net/cover.jpg?param=3000y3000', [72, 72])
    expect(new URL(src!).searchParams.get('param')).toBe('72y72')
  })

  it('uses the longer edge for rectangular NetEase thumbnails and preserves other query parameters', async () => {
    const src = await imageSource('https://p1.music.126.net/cover.jpg?version=1', [120, 96])
    expect(new URL(src!).searchParams.get('param')).toBe('120y120')
    expect(new URL(src!).searchParams.get('version')).toBe('1')
  })

  it('keeps Bilibili thumbnail sizing', async () => {
    expect(await imageSource('https://i0.hdslb.com/bfs/archive/cover.jpg', [96, 64]))
      .toBe('https://i0.hdslb.com/bfs/archive/cover.jpg@96w_64h_1c.webp')
  })

  it('preserves full-size artwork when no thumbnail was requested', async () => {
    const source = 'https://p4.music.126.net/cover.jpg?param=1200y1200'
    expect(await imageSource(source)).toBe(source)
  })

  it('preserves backend-managed cover addresses', async () => {
    const source = 'https://p4.music.126.net/cover.jpg#neri-mod=example'
    expect(await imageSource(source, [72, 72])).toBe(`neri-cover://localhost/${encodeURIComponent(source)}`)
  })
})
