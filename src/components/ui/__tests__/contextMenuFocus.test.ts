// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, ref, type App } from 'vue'
import type { ContextMenuItem } from '@/utils/contextMenu'
import ContextMenu from '../ContextMenu.vue'

const PLAIN: ContextMenuItem[] = [{ id: 'play', label: 'Play' }, { id: 'add', label: 'Add' }]
const open = ref(false)
const items = ref(PLAIN)
let app: App | null = null
const settle = async () => { for (let i = 0; i < 6; i++) await nextTick() }

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  app = createApp(() => [
    h('button', { id: 'more' }),
    h(ContextMenu, {
      open: open.value, x: 0, y: 0, items: items.value,
      'onUpdate:open': (value: boolean) => { open.value = value },
    }),
  ])
  app.mount(document.body.appendChild(document.createElement('div')))
})

afterEach(() => {
  app?.unmount()
  open.value = false
  items.value = PLAIN
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

describe('ContextMenu focus', () => {
  it('focuses the first item once the menu is visible and gives focus back when it closes', async () => {
    const more = document.getElementById('more')!
    // 浏览器不给 visibility: hidden 里的元素焦点，happy-dom 不管这个，所以看聚焦那一刻的样式
    let visibility = ''
    document.addEventListener('focusin', event => {
      visibility = (event.target as HTMLElement).closest<HTMLElement>('[role="menu"]')?.style.visibility ?? visibility
    })
    more.focus()
    open.value = true
    await settle()
    expect(document.activeElement?.textContent).toContain('Play')
    expect(visibility).toBe('visible')

    document.activeElement!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }))
    await settle()
    expect(open.value).toBe(false)
    expect(document.activeElement).toBe(more)
  })

  it('tells which choice is selected and reaches it with the arrow keys', async () => {
    items.value = [{ id: 'title', label: 'Title', checked: false }, { id: 'artist', label: 'Artist', checked: true }]
    open.value = true
    await settle()
    const choices = [...document.querySelectorAll('[role="menuitemradio"]')]
    expect(choices.map(choice => choice.getAttribute('aria-checked'))).toEqual(['false', 'true'])
    expect(document.activeElement).toBe(choices[0])

    document.activeElement!.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true }))
    expect(document.activeElement).toBe(choices[1])
  })
})
