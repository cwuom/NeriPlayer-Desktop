// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createApp, h, type App } from 'vue'
import type { HomeSectionState } from '@/modules/library/neteaseHome'
import type { TrackInfo } from '@/types/track'
import DailyRecommendCard from '../DailyRecommendCard.vue'

vi.mock('vue-i18n', () => ({
  useI18n: () => ({ t: (key: string, params?: { count?: number }) => params?.count ? `${key}:${params.count}` : key, locale: { value: 'en' } }),
}))
vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))

const songs = [{ id: 'netease:1', coverUrl: '' }, { id: 'netease:2', coverUrl: '' }] as TrackInfo[]
const events: string[] = []
let app: App | null = null

function show(section: Partial<HomeSectionState>) {
  const state = { songs: [], loading: false, error: null, ...section } as unknown as HomeSectionState
  app = createApp(() => h(DailyRecommendCard, {
    section: state, onOpen: () => events.push('open'), onPlay: () => events.push('play'), onRetry: () => events.push('retry'),
  }))
  app.mount(document.body.appendChild(document.createElement('div')))
  return {
    subtitle: document.querySelector('.daily-subtitle')!.textContent,
    pills: [...document.querySelectorAll<HTMLButtonElement>('.daily-pill')],
  }
}

afterEach(() => {
  app?.unmount()
  app = null
  events.length = 0
  document.body.innerHTML = ''
})

describe('daily recommend card', () => {
  it('says the refresh failed and offers a retry while the old songs stay playable', () => {
    const { subtitle, pills } = show({ songs, error: 'offline' })
    expect(subtitle).not.toContain('home.daily_card_subtitle')
    pills.forEach(pill => pill.click())
    expect(events).toEqual(['play', 'retry'])
  })

  it('hides the failure once a new refresh is running', () => {
    const { subtitle, pills } = show({ songs, error: 'offline', loading: true })
    expect(subtitle).toBe('home.daily_card_subtitle:2')
    expect(pills).toHaveLength(1)
  })

  it('only offers a retry when there is nothing to play', () => {
    show({ error: 'offline' }).pills.forEach(pill => pill.click())
    expect(events).toEqual(['retry'])
  })
})
