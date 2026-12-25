import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, onScopeDispose, shallowRef } from 'vue'
import { modOf } from '@/modules/mods/__tests__/fixtures'
import { setHookSubscribers } from '@/modules/mods/hooks'
import type { InstalledMod } from '@/modules/mods/types'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/stores/player', () => ({ usePlayerStore: () => ({}) }))
const { afterQuiet, rounds, whileWanted } = await import('../follow')
const { StartedQueue } = await import('../startedQueue')

const running = shallowRef<InstalledMod[]>([])
const wants = (...events: string[]) => modOf({ allowed: ['player.read'], contributions: { events } as never })

describe('following the player only when somebody listens', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    running.value = []
    setHookSubscribers(() => running.value)
  })
  afterEach(() => vi.useRealTimers())

  it('starts with the first mod and stops with the last one', async () => {
    const [start, stop] = [vi.fn(), vi.fn()]
    const scope = effectScope(true)
    scope.run(() => whileWanted(['player.track', 'player.state'], () => {
      start()
      onScopeDispose(stop)
    }))
    expect(start).not.toHaveBeenCalled()
    running.value = [wants('player.state')]
    await nextTick()
    expect(start).toHaveBeenCalledTimes(1)
    // 换成另一个也要的，不用重来
    running.value = [wants('player.track')]
    await nextTick()
    expect(start).toHaveBeenCalledTimes(1)
    running.value = []
    await nextTick()
    expect(stop).toHaveBeenCalledTimes(1)
    scope.stop()
    await nextTick()
    running.value = [wants('player.track')]
    await nextTick()
    expect(start).toHaveBeenCalledTimes(1)
  })

  it('waits for a quiet moment, and forgets it when stopped', () => {
    const act = vi.fn()
    const scope = effectScope(true)
    const later = scope.run(() => afterQuiet(100, act))!
    later.go()
    vi.advanceTimersByTime(60)
    later.go()
    vi.advanceTimersByTime(60)
    expect(act).not.toHaveBeenCalled()
    vi.advanceTimersByTime(40)
    expect(act).toHaveBeenCalledTimes(1)
    later.go()
    scope.stop()
    vi.advanceTimersByTime(200)
    expect(act).toHaveBeenCalledTimes(1)
  })

  it('knows whether an answer is still wanted', () => {
    const scope = effectScope(true)
    const begin = scope.run(rounds)!
    const first = begin()
    expect(first()).toBe(true)
    const second = begin()
    expect([first(), second()]).toEqual([false, true])
    scope.stop()
    expect(second()).toBe(false)
  })
})

describe('the queue a mod started itself', () => {
  const songs = [{ id: 'a' }, { id: 'b' }] as never
  it('is recognized once', () => {
    const started = new StartedQueue()
    started.mark(songs)
    expect([started.take(songs), started.take(songs)]).toEqual([true, false])
    started.mark(songs)
    started.forget()
    expect(started.take(songs)).toBe(false)
  })
})
