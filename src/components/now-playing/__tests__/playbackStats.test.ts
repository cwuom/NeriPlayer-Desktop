// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, reactive, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import en from '@/i18n/en.json'
import NowPlayingPlaybackStats from '../sheet/NowPlayingPlaybackStats.vue'

const mocks = vi.hoisted(() => ({
  player: { currentTrack: null as { id: string; source: string } | null },
  settings: { trackMoodEnabled: true, trackInsightSource: 'netease' },
  stats: { recorded: 0, trackTotal: vi.fn() },
  fetchTrackMoods: vi.fn(),
}))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => mocks.player }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: () => mocks.settings }))
vi.mock('@/stores/playbackStats', () => ({ usePlaybackStatsStore: () => mocks.stats }))
vi.mock('@/modules/insight/trackMoodApi', () => ({ fetchTrackMoods: mocks.fetchTrackMoods }))
vi.mock('@/components/now-playing/sheetContext', () => ({ useNowPlayingSheetContext: () => ({ goBackToMain: vi.fn() }) }))
vi.mock('@/utils/logger', () => ({ createLogger: () => ({ warn() {} }) }))

const stat = (id: string, playCount: number) => ({ identityKey: `key-${id}`, playCount, totalListenMs: 3_900_000, firstPlayedAt: Date.UTC(2025, 2, 4, 12) })
const mood = { moods: [{ mood: 'calm', weight: 0.7 }, { mood: 'sad', weight: 0.3 }], tags: ['Folk'], bpm: 96, source: 'netease', supplement: 'local' }

let app: App | null = null
beforeEach(() => {
  mocks.player = reactive({ currentTrack: { id: 'a', source: 'netease' } })
  mocks.settings.trackMoodEnabled = true
  mocks.stats = reactive({
    recorded: 0,
    trackTotal: vi.fn().mockImplementation(async (track: { id: string }) => stat(track.id, 12)),
  })
  mocks.fetchTrackMoods.mockReset().mockImplementation(async ([key]: string[]) => ({ [key!]: mood }))
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

async function settle() {
  for (let i = 0; i < 8; i++) await nextTick()
}

async function mount() {
  const root = document.body.appendChild(document.createElement('div'))
  app = createApp(NowPlayingPlaybackStats)
  app.use(createI18n({ legacy: false, locale: 'en', messages: { en } }))
  app.mount(root)
  await settle()
  return () => root.textContent!.replace(/\s+/g, ' ')
}

describe('NowPlayingPlaybackStats', () => {
  it('shows plays, listening time, the first play and the mood of the song', async () => {
    const text = await mount()
    expect(text()).toContain('12')
    expect(text()).toMatch(/1\s*h.*5\s*m/)
    expect(text()).toContain('2025')
    expect(text()).toMatch(/Calm 70%.*Sad 30%.*Folk.*96 BPM/)
    expect(text()).toMatch(/Source: \S.* \+ \S/)
    expect(mocks.fetchTrackMoods).toHaveBeenCalledWith(['key-a'], 'netease')
  })

  it('follows the playing song and drops a slow answer for the previous one', async () => {
    let answerA!: (value: unknown) => void
    mocks.stats.trackTotal.mockImplementationOnce(() => new Promise(resolve => { answerA = resolve }))
    const text = await mount()
    mocks.player.currentTrack = { id: 'b', source: 'netease' }
    await settle()
    answerA(stat('a', 999))
    await settle()
    expect(text()).toContain('12')
    expect(text()).not.toContain('999')
  })

  it('shows the numbers and the mood in one step, without flashing a loading text', async () => {
    let answerMood!: (value: unknown) => void
    mocks.fetchTrackMoods.mockImplementationOnce(() => new Promise(resolve => { answerMood = resolve }))
    const text = await mount()
    expect(text()).not.toContain('12')
    expect(text()).not.toContain(en.common.loading)
    answerMood({ 'key-a': mood })
    await settle()
    expect(text()).toMatch(/12.*Calm 70%/)
  })

  it('says so when the song has no record, and lets a failed read be retried', async () => {
    mocks.stats.trackTotal.mockResolvedValueOnce(null)
    const text = await mount()
    expect(text()).toContain(en.stats.empty)
    expect(mocks.fetchTrackMoods).not.toHaveBeenCalled()

    mocks.stats.trackTotal.mockRejectedValueOnce(new Error('ipc down'))
    mocks.player.currentTrack = { id: 'b', source: 'netease' }
    await settle()
    expect(text()).toContain(en.player.load_failed)
    document.querySelector<HTMLButtonElement>('.np-more-text-btn')!.click()
    await settle()
    expect(text()).toContain('12')
  })

  it('fills in once the first listen of a song has been recorded', async () => {
    mocks.stats.trackTotal.mockResolvedValueOnce(null)
    const text = await mount()
    expect(text()).toContain(en.stats.empty)
    mocks.stats.recorded++
    await settle()
    expect(text()).not.toContain(en.stats.empty)
    expect(text()).toMatch(/12.*Calm 70%/)
  })

  it('leaves the mood out when recognition is off or cannot be read', async () => {
    mocks.settings.trackMoodEnabled = false
    const text = await mount()
    expect(mocks.fetchTrackMoods).not.toHaveBeenCalled()
    mocks.settings.trackMoodEnabled = true
    mocks.fetchTrackMoods.mockRejectedValueOnce(new Error('locked'))
    mocks.player.currentTrack = { id: 'b', source: 'netease' }
    await settle()
    expect(text()).toContain('12')
    expect(text()).not.toContain('BPM')
  })
})
