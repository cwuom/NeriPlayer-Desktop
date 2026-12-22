// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, ref, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import { dislikeArtistChoices, type DislikeArtistChoice } from '@/modules/netease/dislikedArtists'
import NowPlayingDislikeArtists from '../sheet/NowPlayingDislikeArtists.vue'

const choices = dislikeArtistChoices('A-Lin / 林俊杰', [{ id: 7, name: 'A-Lin' }, { id: 3684, name: '林俊杰' }])

let app: App | null = null
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

describe('NowPlayingDislikeArtists', () => {
  it('marks artists one by one and shows which ones are marked', async () => {
    const marked = ref(new Set<string>())
    const back = vi.fn()
    const toggle = vi.fn((choice: DislikeArtistChoice) => { marked.value = new Set([choice.keys[0]]) })
    app = createApp({
      render: () => h(NowPlayingDislikeArtists, {
        choices, isMarked: (choice: DislikeArtistChoice) => marked.value.has(choice.keys[0]), onToggle: toggle, onBack: back,
      }),
    })
    app.use(createI18n({ legacy: false, locale: 'en', missingWarn: false, fallbackWarn: false, messages: { en: {} } }))
    const root = document.createElement('div')
    document.body.append(root)
    app.mount(root)

    // 原生按钮：Tab 能聚焦，回车和空格能切换
    const options = [...root.querySelectorAll<HTMLButtonElement>('button[role="checkbox"]')]
    expect(options.map(option => option.textContent)).toEqual([expect.stringContaining('A-Lin'), expect.stringContaining('林俊杰')])
    options[1].click()
    await nextTick()
    expect(toggle).toHaveBeenCalledWith(choices[1])
    expect(options.map(option => option.getAttribute('aria-checked'))).toEqual(['false', 'true'])

    root.querySelector<HTMLButtonElement>('.np-more-back')!.click()
    expect(back).toHaveBeenCalledOnce()
  })
})
