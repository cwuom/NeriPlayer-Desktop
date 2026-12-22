// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, type App } from 'vue'
import GlidePill from '../GlidePill.vue'

const ROW_HEIGHT = 40
const LIST = { left: 10, top: 20, width: 200 }
const props = reactive<{ follow?: string }>({})
let app: App

/** 列表：分组标题占第一格，下面三行，每格高 40 */
function mount(follow?: string) {
  props.follow = follow
  app = createApp({
    render: () => h('nav', [
      h(GlidePill, props),
      h('p', { class: 'title' }, 'Group'),
      ...['a', 'b', 'c'].map(id => h('button', { id, 'data-glide': '', 'data-glide-active': props.follow === id ? '' : undefined }, [h('span', id)])),
    ]),
  })
  app.mount(document.body.appendChild(document.createElement('div')))
}
const list = () => document.querySelector('nav') as HTMLElement
const pill = () => document.querySelector('.glide-pill') as HTMLElement
const shown = () => pill().classList.contains('shown')
async function point(selector: string) {
  document.querySelector(selector)!.dispatchEvent(new Event('pointerover', { bubbles: true }))
  await nextTick()
}

describe('list highlight', () => {
  beforeEach(() => {
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      const slot = ['a', 'b', 'c'].indexOf(this.id) + 1
      return new DOMRect(LIST.left, LIST.top + (this.id ? slot * ROW_HEIGHT : 0), LIST.width, ROW_HEIGHT)
    })
  })
  afterEach(() => {
    app.unmount()
    document.body.innerHTML = ''
    vi.restoreAllMocks()
  })

  it('covers the pointed row and hides everywhere else', async () => {
    mount()
    expect(shown()).toBe(false)
    await point('#b span')
    expect(shown()).toBe(true)
    expect(pill().style.transform).toBe('translate(0px, 80px)')
    expect([pill().style.width, pill().style.height]).toEqual(['200px', '40px'])
    await point('#c')
    expect(pill().style.transform).toBe('translate(0px, 120px)')

    await point('.title')
    expect(shown()).toBe(false)
    await point('#a')
    expect(shown()).toBe(true)
    list().dispatchEvent(new Event('pointerleave'))
    await nextTick()
    expect(shown()).toBe(false)
  })

  it('stays on the current item while the pointer moves', async () => {
    mount('a')
    await nextTick()
    expect(pill().style.transform).toBe('translate(0px, 40px)')
    await point('#c')
    await point('.title')
    expect(shown()).toBe(true)
    expect(pill().style.transform).toBe('translate(0px, 40px)')
    props.follow = 'c'
    await vi.waitFor(() => expect(pill().style.transform).toBe('translate(0px, 120px)'))
  })
})
