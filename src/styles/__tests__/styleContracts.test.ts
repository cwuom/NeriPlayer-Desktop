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
})
