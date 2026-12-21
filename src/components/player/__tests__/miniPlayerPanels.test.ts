// @vitest-environment happy-dom
import { readFileSync } from 'node:fs'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, ref, type App } from 'vue'
import MiniPlayerPanels from '../MiniPlayerPanels.vue'

const mocks = vi.hoisted(() => ({
  player: null as unknown as { currentTrack: { id: string } | null },
  openMenu: vi.fn(),
}))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))
vi.mock('../../QueuePanel.vue', () => ({ default: { render: () => h('div', { class: 'queue' }) } }))
vi.mock('../../ListenTogetherPanel.vue', () => ({
  default: { props: ['open'], render(this: { open: boolean }) { return this.open ? h('div', { class: 'lt' }) : null } },
}))
vi.mock('../../TrackContextMenu.vue', () => ({
  default: { setup: (_: unknown, { expose }: { expose: (value: object) => void }) => {
    expose({ open: mocks.openMenu })
    return () => null
  } },
}))

let app: App | null = null
const panels = ref<InstanceType<typeof MiniPlayerPanels> | null>(null)
const shown = () => [...document.querySelectorAll('.queue, .lt')].map(element => element.className.split(' ')[0])

beforeEach(() => {
  mocks.openMenu.mockClear()
  mocks.player = reactive({ currentTrack: { id: 'a' } })
  // 与 App.vue 相同：迷你播放器按曲目换 key，面板不带 key
  app = createApp({
    render: () => [
      h('div', { key: `mini:${mocks.player.currentTrack?.id}`, class: 'mini' }),
      h(MiniPlayerPanels, { ref: panels }),
    ],
  })
  app.mount(document.body.appendChild(document.createElement('div')))
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

describe('MiniPlayerPanels', () => {
  it('keeps the open panel when the song changes', async () => {
    panels.value!.toggleQueue()
    await nextTick()
    const [mini, queue] = [document.querySelector('.mini'), document.querySelector('.queue')]
    mocks.player.currentTrack = { id: 'b' }
    await nextTick()
    expect(document.querySelector('.mini')).not.toBe(mini)
    expect(document.querySelector('.queue')).toBe(queue)
  })

  it('shows one panel at a time and opens the menu for the current song', async () => {
    panels.value!.toggleQueue()
    panels.value!.toggleListenTogether()
    await nextTick()
    expect(document.querySelector('.lt')).not.toBeNull()
    panels.value!.toggleListenTogether()
    await nextTick()
    expect(shown()).not.toContain('lt')

    const event = new MouseEvent('contextmenu')
    panels.value!.openTrackMenu(event)
    expect(mocks.openMenu).toHaveBeenCalledWith(event, { id: 'a' })
  })

  it('is mounted outside the mini player, which is rebuilt for every song', () => {
    const miniPlayer = readFileSync('src/components/MiniPlayer.vue', 'utf8')
    expect(miniPlayer).not.toMatch(/<(QueuePanel|ListenTogetherPanel|TrackContextMenu)/)
    const mounted = readFileSync('src/App.vue', 'utf8').match(/<MiniPlayerPanels[^>]*>/)?.[0]
    expect(mounted).toBeDefined()
    expect(mounted).not.toContain(':key')
  })
})
