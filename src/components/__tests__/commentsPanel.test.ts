// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, type App } from 'vue'
import { createInvokeRouter, deferred, flushPromises } from '@/stores/__tests__/storeTestUtils'
import type { TrackInfo } from '@/types/track'
import CommentsPanel from '../CommentsPanel.vue'

const mocks = vi.hoisted(() => ({
  router: null as ReturnType<typeof import('@/stores/__tests__/storeTestUtils').createInvokeRouter> | null,
}))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string, args?: Record<string, unknown>) => mocks.router!.invoke(command, args),
}))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key, locale: { value: 'en' } }) }))
vi.mock('@/stores/auth', () => ({ useAuthStore: () => ({ netease: { loggedIn: true }, bilibili: { loggedIn: false } }) }))
vi.mock('@/stores/toast', () => ({ useToastStore: () => ({ error: vi.fn() }) }))
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/ui/ContextMenu.vue', () => ({ default: { render: () => null } }))

function track(id: string): TrackInfo {
  return { id, title: id, artist: '', album: '', durationMs: 1000, coverUrl: '', audioUrl: '' }
}

function pageWith(content: string) {
  const comment = {
    id: content, user_name: 'user', avatar_url: null, user_level: null, content, time_ms: 0, like_count: 0,
    liked: false, reply_count: null, quotes: [], preview_replies: [], emotes: [], images: [],
  }
  return { items: [comment], total: 1, has_more: false, cursor: null }
}

let app: App | null = null
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

describe('CommentsPanel', () => {
  it('loads the comments of the new song when the old ones arrived after the panel was closed', async () => {
    const invoke = mocks.router = createInvokeRouter()
    const stale = deferred<unknown>()
    invoke.on('get_comments', () => stale.promise, () => pageWith('comment on 2'))
    const props = reactive({ open: true, track: track('netease:1') })
    app = createApp({ render: () => h(CommentsPanel, props) })
    app.mount(document.body.appendChild(document.createElement('div')))
    await flushPromises()

    // 首屏还没返回就关掉面板，随后切歌，旧评论才到
    props.open = false
    await nextTick()
    props.track = track('netease:2')
    await nextTick()
    stale.resolve(pageWith('comment on 1'))
    await flushPromises()

    props.open = true
    await nextTick()
    expect(invoke.callsOf('get_comments').map(call => call.args?.target)).toEqual(['1', '2'])
    // 加载提示离场后列表才上屏
    await vi.waitFor(() => expect(document.body.textContent).toContain('comment on 2'))
    expect(document.body.textContent).not.toContain('comment on 1')
  })

  it('does not post the draft with the Enter that finishes an input-method word', async () => {
    const invoke = mocks.router = createInvokeRouter()
    invoke.on('get_comments', () => pageWith('first'))
    invoke.on('send_comment', () => ({ kind: 'success' }))
    app = createApp({ render: () => h(CommentsPanel, { open: true, track: track('netease:1') }) })
    app.mount(document.body.appendChild(document.createElement('div')))
    await flushPromises()

    const draft = await vi.waitFor(() => {
      const field = document.querySelector('textarea')
      expect(field).not.toBeNull()
      return field!
    })
    draft.value = 'にほん'
    draft.dispatchEvent(new Event('input'))
    await nextTick()
    const enter = (keyCode: number) => draft.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', keyCode, bubbles: true, cancelable: true }))
    enter(229)
    await flushPromises()
    expect(invoke.callsOf('send_comment')).toHaveLength(0)
    enter(13)
    await flushPromises()
    expect(invoke.callsOf('send_comment')).toHaveLength(1)
  })
})
