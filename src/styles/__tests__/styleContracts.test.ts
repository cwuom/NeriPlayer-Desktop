import { readdirSync, readFileSync } from 'node:fs'
import { describe, expect, it } from 'vitest'

const files = readdirSync('src', { recursive: true, encoding: 'utf8' })
  .filter(path => /\.(?:vue|scss)$/.test(path))
  .map(path => path.replaceAll('\\', '/'))

function filesWith(pattern: RegExp) {
  return files.filter(path => pattern.test(readFileSync(`src/${path}`, 'utf8')))
}

describe('style contracts', () => {
  // 只写深色底、不换文字颜色的面板，在浅色主题下是深底黑字
  it('draws the dark player panels through the shared mixin', () => {
    expect(filesWith(/var\(--np-panel\)/)).toEqual(['styles/np-panel.scss'])
  })

  // MiSans 700 以上只有一个 5 MB 的 Bold 文件，界面上用一个字就要当场解压；只有歌词需要这么粗
  it('keeps the heaviest font file out of the interface', () => {
    expect(filesWith(/font-weight:\s*(?:7(?!00)\d\d|[89]\d\d)/)).toEqual(['components/LyricsView.vue'])
  })

  // 一直循环的动画若改尺寸或位置属性，整页会每帧重新排版；transform 和 opacity 由合成线程处理
  it('never loops an animation that relayouts the page', () => {
    const relayouts = files.flatMap((path) => {
      const source = readFileSync(`src/${path}`, 'utf8')
      return [...source.matchAll(/@keyframes\s+([\w-]+)\s*\{((?:[^{}]*\{[^{}]*\})*)/g)]
        .filter(([, name, body]) =>
          /[{;\s](?:width|height|top|right|bottom|left|margin[\w-]*|padding[\w-]*|inset[\w-]*|font-size):/.test(body)
          && new RegExp(`animation:[^;]*\\b${name}\\b[^;]*\\binfinite\\b`).test(source))
        .map(([, name]) => `${path}: ${name}`)
    })
    expect(relayouts).toEqual([])
  })
})
