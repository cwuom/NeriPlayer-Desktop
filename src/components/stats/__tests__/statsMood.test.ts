// @vitest-environment happy-dom
import { createApp, h, nextTick, reactive, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import { afterEach, describe, expect, it, vi } from 'vitest'
import en from '@/i18n/en.json'
import { MUSIC_MOODS, type MusicMood } from '@/modules/insight/musicMood'
import type { MoodListeningInsights } from '@/modules/insight/moodListening'
import type { TrackStat } from '@/stores/playbackStats'
import StatsMood from '../StatsMood.vue'

vi.mock('@/components/BilibiliCoverImage.vue', () => ({ default: { render: () => null } }))

let app: App | null = null
afterEach(() => {
  app?.unmount()
  document.body.innerHTML = ''
})

const stat = (name: string) => ({ identityKey: name, name, artist: 'artist', totalListenMs: 60_000 }) as TrackStat

async function mount() {
  const state = reactive({
    insights: {
      moods: MUSIC_MOODS.slice(0, 11).map((mood, index) => ({ mood, share: index < 9 ? 0.11 : 0.005, tracks: [stat(`song-${index}`)] })),
      tags: [{ tag: 'Pop', listenMs: 1, trackCount: 3 }],
      analyzedTracks: 8,
    } as MoodListeningInsights<TrackStat>,
  })
  const onPlay = vi.fn()
  const root = document.createElement('div')
  document.body.append(root)
  app = createApp(() => h(StatsMood, { insights: state.insights, totalTracks: 10, isCurrent: () => false, onPlay }))
  app.use(createI18n({ legacy: false, locale: 'en', messages: { en } }))
  app.mount(root)
  await nextTick()
  const chip = (mood: MusicMood) => [...root.querySelectorAll<HTMLButtonElement>('button.mood-chip')]
    .find(button => button.textContent?.toLowerCase().includes(mood))!
  return { root, state, onPlay, chip }
}

describe('StatsMood', () => {
  it('lists every sizeable mood, merges the tiny ones and shows coverage and tags', async () => {
    const { root } = await mount()
    expect(root.querySelectorAll('button.mood-chip')).toHaveLength(9)
    expect(root.querySelector('.mood-chip.other')?.textContent).toContain('1%')
    expect(root.querySelector('.card-subtitle')?.textContent).toContain('8 of 10')
    expect(root.querySelector('.tag-chip')?.textContent).toContain('Pop')
    expect(root.querySelector('.mood-spectrum')?.getAttribute('aria-label')).toContain('Happy 11%')
  })

  it('lists the songs of the chosen mood, switches between moods and closes again', async () => {
    const { root, chip, onPlay } = await mount()
    const panel = () => root.querySelector('.mood-tracks')!
    expect(panel().classList.contains('open')).toBe(false)

    chip('happy').click()
    await nextTick()
    expect(panel().classList.contains('open')).toBe(true)
    expect(chip('happy').getAttribute('aria-pressed')).toBe('true')
    root.querySelector<HTMLButtonElement>('.track-row')!.click()
    expect(onPlay.mock.calls[0][0].name).toBe('song-0')

    chip('energetic').click()
    await nextTick()
    expect(root.querySelector('.track-title')?.textContent).toBe('song-1')

    chip('energetic').click()
    await nextTick()
    expect(panel().classList.contains('open')).toBe(false)
  })

  it('closes the list when the chosen mood leaves the period', async () => {
    const { root, chip, state } = await mount()
    chip('happy').click()
    await nextTick()
    state.insights = { ...state.insights, moods: state.insights.moods.slice(1) }
    await nextTick()
    await nextTick()
    expect(root.querySelector('.mood-tracks')!.classList.contains('open')).toBe(false)
  })
})
