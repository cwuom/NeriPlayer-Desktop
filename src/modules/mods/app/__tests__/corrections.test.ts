import { describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'
import { SongCorrections, type Relabel } from '../corrections'
import { labelsOf, originalOf, relabeled } from '../labels'

const song = (id: string, title = id): TrackInfo => (
  { id, title, artist: 'A', album: '', durationMs: 1, coverUrl: '', audioUrl: '' }
)
const always = () => true

/** 队列和正在播放处各有一份同样的歌 */
function player(...queue: TrackInfo[]) {
  const state = { queue, current: { ...queue[0] } }
  const apply = vi.fn((change: Relabel) => {
    state.queue = state.queue.map(change)
    state.current = change(state.current)
  })
  return { state, apply }
}

describe('names mods show for a playing song', () => {
  it('changes both copies of the song and puts the first name back', async () => {
    const { state, apply } = player(song('c1:1', '原名'), song('c1:2'))
    const corrections = new SongCorrections(async track => ({ ...track, title: '新名' }), apply)
    await corrections.correct(state.current, always)
    expect([state.current.title, state.queue[0].title, state.queue[1].title]).toEqual(['新名', '新名', 'c1:2'])
    expect(originalOf(state.current).title).toBe('原名')
    corrections.restore()
    expect([state.current.title, state.queue[0].title]).toEqual(['原名', '原名'])
    expect(originalOf(state.current)).toBe(state.current)
  })

  it('goes back to the name another mod gave the song in a list', async () => {
    const listed = relabeled(song('c2:1', '原名'), { title: '列表里的名字' })
    const { state, apply } = player(listed)
    const ask = vi.fn(async (track: TrackInfo) => ({ ...track, title: '播放时的名字' }))
    const corrections = new SongCorrections(ask, apply)
    await corrections.correct(state.current, always)
    expect(ask.mock.calls[0][0].title).toBe('原名')
    expect(originalOf(state.queue[0]).title).toBe('原名')
    corrections.restore()
    expect([state.current.title, state.queue[0].title]).toEqual(['列表里的名字', '列表里的名字'])
    expect(originalOf(state.current).title).toBe('原名')
    expect(originalOf(state.queue[0]).title).toBe('原名')
  })

  it('asks once for a song until its own name changes', async () => {
    const { state, apply } = player(song('c3:1', '原名'))
    const ask = vi.fn(async (track: TrackInfo) => track)
    const corrections = new SongCorrections(ask, apply)
    await corrections.correct(state.current, always)
    await corrections.correct(state.current, always)
    expect(ask).toHaveBeenCalledTimes(1)
    await corrections.correct(song('c3:1', '用户改的'), always)
    expect(ask).toHaveBeenCalledTimes(2)
    expect(apply).not.toHaveBeenCalled()
  })

  it('leaves the song alone when another one is playing by the time the mod answers', async () => {
    const { state, apply } = player(song('c4:1'))
    const corrections = new SongCorrections(async track => ({ ...track, title: '晚了' }), apply)
    await corrections.correct(state.current, () => false)
    expect(apply).not.toHaveBeenCalled()
  })

  it('uses the own name of a song the user edited in the meantime', async () => {
    const { state, apply } = player(song('c5:1', '原名'))
    const corrections = new SongCorrections(async track => ({ ...track, title: '新名' }), apply)
    await corrections.correct(state.current, always)
    state.queue = [{ ...state.queue[0], title: '用户改的' }]
    corrections.restore()
    expect(state.queue[0].title).toBe('用户改的')
    expect(labelsOf(state.current).title).toBe('原名')
  })
})
