import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { LyricLine } from '@/types/track'
import { alignLyrics, forgetLyricAlignment, restoreLyricTimes, wordAlignmentText, type WordAlignmentState } from '../wordAlignment'
import zhCN from '@/i18n/zh-CN.json'
import en from '@/i18n/en.json'

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: mocks.invoke,
  Channel: class { constructor(public onmessage: unknown) {} },
}))

const line: LyricLine = {
  startMs: 1000.4, durationMs: 2000.6, text: '歌', words: [{ startMs: 1000.5, durationMs: NaN, text: '歌' }], translation: 'song',
}
const song = { recording: 'netease:1', offsetSource: 'netease' }
const whole = { ...line, startMs: 1000, durationMs: 2001, words: [{ startMs: 1001, durationMs: 0, text: '歌' }] }

describe('word alignment commands', () => {
  beforeEach(() => { mocks.invoke.mockReset().mockResolvedValue({ status: 'stopped' }) })

  it('sends whole milliseconds, as the backend stores integers', async () => {
    await alignLyrics({ lines: [line], song, generation: 7, lyricOffsetMs: -120.5, recalibrate: false }, () => {})
    expect(mocks.invoke.mock.calls[0]).toMatchObject(['align_lyrics', {
      request: { lines: [whole], song, generation: 7, lyricOffsetMs: -120, recalibrate: false },
    }])
    await restoreLyricTimes([line])
    expect(mocks.invoke).toHaveBeenLastCalledWith('restore_lyric_times', { lines: [whole] })
    await forgetLyricAlignment([line], song, 7)
    expect(mocks.invoke).toHaveBeenLastCalledWith('forget_lyric_alignment', { lines: [whole], song, generation: 7 })
    expect(line.startMs).toBe(1000.4)
  })
})

describe('word alignment status', () => {
  it('has a text in the locales for every state', () => {
    const states: WordAlignmentState[] = [
      ...(['idle', 'waiting', 'metered', 'nativeTimes', 'noMatch', 'unsupportedLyrics', 'audioFailed', 'modelFailed'] as const).map(kind => ({ kind })),
      { kind: 'listening', progress: 0.456 },
      { kind: 'aligned', trustedLines: 3, totalLines: 4, recalibrated: false },
      { kind: 'aligned', trustedLines: 3, totalLines: 4, recalibrated: true },
    ]
    const keys = new Set(states.map(state => wordAlignmentText(state, true).key))
    expect(keys.size).toBe(states.length)
    for (const key of keys) {
      const name = key.replace('word_alignment.', '') as keyof typeof zhCN.word_alignment
      expect(zhCN.word_alignment[name], key).toBeTruthy()
      expect(en.word_alignment[name], key).toBeTruthy()
    }
    expect(wordAlignmentText({ kind: 'listening', progress: 0.456 }, true).params).toEqual({ percent: 46 })
    expect(wordAlignmentText({ kind: 'noMatch' }, false).key).toBe('word_alignment.no_lyrics')
  })
})
