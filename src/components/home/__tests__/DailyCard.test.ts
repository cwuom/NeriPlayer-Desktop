// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, nextTick, type App } from 'vue'
import type { HomeSectionState } from '@/modules/library/neteaseHome'
import type { TrackInfo } from '@/types/track'
import DailyCard from '../DailyCard.vue'

const player = vi.hoisted(() => ({ currentTrack: null as { id: string } | null, isPlaying: false, togglePlayPause: vi.fn() }))
vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string) => key }) }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => player }))
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))

const songs = [{ id: 'netease:1', title: 'First', artist: 'A', coverUrl: '' }, { id: 'netease:2', title: 'Second', artist: 'B', coverUrl: '' }] as TrackInfo[]
const events: string[] = []
let app: App | null = null

async function show(section: Partial<HomeSectionState>) {
  const state = { songs: [], loading: false, error: null, ...section } as unknown as HomeSectionState
  app = createApp(() => h(DailyCard, {
    title: 'Daily', note: '', section: state,
    onMore: () => events.push('more'), onPlay: () => events.push('play'), onRetry: () => events.push('retry'),
  }))
  app.mount(document.body.appendChild(document.createElement('div')))
  await nextTick()
  return {
    status: document.querySelector('.daily-highlights')!.textContent,
    buttons: [...document.querySelectorAll<HTMLButtonElement>('.daily-actions button')],
  }
}

afterEach(() => {
  app?.unmount()
  app = null
  events.length = 0
  Object.assign(player, { currentTrack: null, isPlaying: false })
  player.togglePlayPause.mockClear()
  document.body.innerHTML = ''
})

describe('daily card', () => {
  it('plays from the first song and opens the full list', async () => {
    const { status, buttons } = await show({ songs })
    expect(status).toBe('First · Second')
    buttons.forEach(button => button.click())
    expect(events).toEqual(['play', 'more'])
  })

  it('pauses instead of starting over when the mix is already playing', async () => {
    Object.assign(player, { currentTrack: { id: 'netease:2' }, isPlaying: true })
    const { buttons } = await show({ songs })
    buttons[0].click()
    expect(events).toEqual([])
    expect(player.togglePlayPause).toHaveBeenCalledOnce()
  })

  it('says the refresh failed and offers a retry while the old songs stay playable', async () => {
    const { status, buttons } = await show({ songs, error: 'offline' })
    expect(status).toBe('home.recommend_load_failed')
    buttons.forEach(button => button.click())
    expect(events).toEqual(['play', 'retry'])
  })

  it('hides the failure once a new refresh is running', async () => {
    const { status, buttons } = await show({ songs, error: 'offline', loading: true })
    expect(status).toBe('First · Second')
    buttons.forEach(button => button.click())
    expect(events).toEqual(['play', 'more'])
  })

  it('only offers a retry when there is nothing to play', async () => {
    const { buttons } = await show({ error: 'offline' })
    buttons.forEach(button => button.click())
    expect(events).toEqual(['retry'])
  })
})
