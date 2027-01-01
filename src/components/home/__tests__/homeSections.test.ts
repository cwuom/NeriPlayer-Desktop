// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, reactive, ref, type App, type Component } from 'vue'
import type { HomeSectionState } from '@/modules/library/neteaseHome'
import { roamingModeById, type RoamingMode } from '@/modules/netease/roamingModes'
import type { TrackInfo } from '@/types/track'

const mocks = vi.hoisted(() => ({ roaming: null as unknown as { activeMode: RoamingMode | null } }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key, te: () => false }) }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({ currentTrack: null, isPlaying: false }) }))
vi.mock('@/stores/roaming', () => ({ useRoamingStore: () => mocks.roaming }))
vi.mock('@/composables/useTrackActivation', () => ({ useTrackActivation: () => ({ onTrackClick: (_event: MouseEvent, run: () => void) => run() }) }))
vi.mock('@/composables/useScrollRow', async () => {
  const { ref: createRef } = await import('vue')
  return { useScrollRow: () => ({ canPrev: createRef(false), canNext: createRef(false), updateEdges() {}, page() {}, pageBy() {} }) }
})
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/ui/GlidePill.vue', () => ({ default: { render: () => null } }))
vi.mock('@/components/player/PlayPauseGlyph.vue', () => ({ default: { render: () => null } }))

const { default: HomeShelf } = await import('../HomeShelf.vue')
const { default: HomeTrackList } = await import('../HomeTrackList.vue')
const { default: RoamingCard } = await import('../RoamingCard.vue')

let app: App | null = null
async function mount(component: Component) {
  app = createApp(component)
  app.mount(document.body.appendChild(document.createElement('div')))
  await nextTick()
}
afterEach(() => {
  app?.unmount()
  document.body.innerHTML = ''
})

const items = () => [...document.querySelectorAll<HTMLElement>('[data-rove]')]
const tabStops = () => items().map(item => item.tabIndex)
const song = (id: string) => ({ id, title: id, artist: 'A', durationMs: 0 }) as TrackInfo

describe('tab stops after a refresh', () => {
  it('keeps one in a song list when the focused song is gone', async () => {
    const section = reactive({ songs: ['a', 'b', 'c'].map(song), loading: false, error: null }) as unknown as HomeSectionState
    await mount(() => h(HomeTrackList, { title: 'Songs', section }))
    expect(tabStops()).toEqual([0, -1, -1])
    items()[2].focus()
    expect(tabStops()).toEqual([-1, -1, 0])
    section.songs = ['a', 'b'].map(song)
    await nextTick()
    expect(tabStops()).toEqual([0, -1])
  })

  it('keeps one in a shelf when the focused card is gone', async () => {
    const cards = ref(['a', 'b'])
    await mount(() => h(HomeShelf, { title: 'Cards' }, () => cards.value.map(id => h('a', { key: id, href: '#', 'data-rove': '' }, id))))
    items()[1].focus()
    expect(tabStops()).toEqual([-1, 0])
    cards.value = ['a']
    await nextTick()
    expect(tabStops()).toEqual([0])
    cards.value = ['a', 'c', 'd']
    await nextTick()
    expect(tabStops()).toEqual([0, -1, -1])
  })
})

describe('a long song list', () => {
  it('makes only the nearby columns and keeps the width of the others', async () => {
    const section = reactive({ songs: Array.from({ length: 50 }, (_, index) => song(String(index))), loading: false, error: null }) as unknown as HomeSectionState
    await mount(() => h(HomeTrackList, { title: 'Songs', section, boxed: true }))
    // 一列五首，先有三列，剩下七列空着
    expect(items()).toHaveLength(15)
    expect(document.querySelectorAll('.column-gap')).toHaveLength(7)
    expect(items()[0].getAttribute('aria-setsize')).toBe('50')
  })

  it('has every song ready as soon as the keyboard comes in', async () => {
    const section = reactive({ songs: Array.from({ length: 50 }, (_, index) => song(String(index))), loading: false, error: null }) as unknown as HomeSectionState
    await mount(() => h(HomeTrackList, { title: 'Songs', section, boxed: true }))
    items()[0].focus()
    await nextTick()
    items()[0].dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }))
    expect(document.activeElement).toBe(items()[49])
    expect(document.querySelectorAll('.column-gap')).toHaveLength(0)
  })
})

describe('song row actions', () => {
  it('never starts playback from the area around the buttons', async () => {
    const section = reactive({ songs: [song('a')], loading: false, error: null }) as unknown as HomeSectionState
    const play = vi.fn()
    const openMenu = vi.fn()
    await mount(() => h(HomeTrackList, { title: 'Songs', section, onPlay: play, onSongMenu: openMenu }))
    const actions = document.querySelector<HTMLElement>('.track-actions')!
    actions.click()
    actions.querySelector<HTMLElement>('[title="home.more"]')!.click()
    expect(openMenu).toHaveBeenCalledOnce()
    expect(play).not.toHaveBeenCalled()
    items()[0].click()
    expect(play).toHaveBeenCalledOnce()
  })
})

describe('roaming card colours', () => {
  it('waits for the newest colour to cover the card when stations change quickly', async () => {
    mocks.roaming = reactive({ activeMode: null })
    await mount(RoamingCard)
    const layers = () => [...document.querySelectorAll<HTMLElement>('.aura')]
    const settle = async (layer: HTMLElement) => {
      layer.dispatchEvent(new Event('animationend'))
      await nextTick()
    }
    for (const id of ['NIGHT_EMO', 'RELAX']) {
      mocks.roaming.activeMode = roamingModeById(id)
      await nextTick()
    }
    const [, middle, top] = layers()
    await settle(middle)
    expect(layers()).toHaveLength(3)
    expect(top.classList.contains('flood')).toBe(true)
    await settle(top)
    expect(layers()).toEqual([top])
  })
})
