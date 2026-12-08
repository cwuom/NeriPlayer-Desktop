import { describe, expect, it } from 'vitest'
import { effectScope, reactive } from 'vue'
import { trackSwitchCounter } from '@/stores/player/trackSwitches'

type Track = { id: string; playlistKey?: string; title?: string }

function playerWith(track: Track | null) {
  return reactive({ currentTrack: track as Track | null })
}

describe('trackSwitchCounter', () => {
  it('counts every switch, so A → B → A is not mistaken for staying on A', () => {
    const player = playerWith({ id: 'a', playlistKey: 'q:1' })
    const switches = trackSwitchCounter(player)
    const before = switches.value
    const a = player.currentTrack
    player.currentTrack = { id: 'b', playlistKey: 'q:2' }
    player.currentTrack = a
    expect(switches.value).toBe(before + 2)
  })

  it('treats the same song at another queue position as a switch, but not a metadata edit', () => {
    const player = playerWith({ id: 'a', playlistKey: 'q:1' })
    const switches = trackSwitchCounter(player)
    player.currentTrack = { id: 'a', playlistKey: 'q:1', title: '改过的标题' }
    expect(switches.value).toBe(0)
    player.currentTrack = { id: 'a', playlistKey: 'q:5' }
    expect(switches.value).toBe(1)
  })

  it('keeps counting after the component that first asked for it is unmounted', () => {
    const player = playerWith({ id: 'a' })
    const component = effectScope()
    const switches = component.run(() => trackSwitchCounter(player))!
    component.stop()
    player.currentTrack = { id: 'b' }
    player.currentTrack = { id: 'a' }
    expect(switches.value).toBe(2)
    expect(trackSwitchCounter(player)).toBe(switches)
  })
})
