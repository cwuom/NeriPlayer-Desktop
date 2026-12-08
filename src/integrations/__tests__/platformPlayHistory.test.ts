import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/stores/auth', () => ({ AUTH_CHANGED_EVENT: 'neri:auth-changed' }))
vi.mock('@/stores/player', () => ({ usePlayerStore: vi.fn() }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: vi.fn() }))

import { subscribePlayHistoryAccountChanges } from '../platformPlayHistory'

const changed = (target: EventTarget, platform: unknown, accountChanged?: boolean) =>
  target.dispatchEvent(new CustomEvent('neri:auth-changed', { detail: { platform, accountChanged } }))

describe('subscribePlayHistoryAccountChanges', () => {
  it('maps NetEase and Bilibili account changes and ignores the others', () => {
    const target = new EventTarget()
    const seen: string[] = []
    const stop = subscribePlayHistoryAccountChanges(platform => seen.push(platform), target)

    changed(target, 'netease')
    changed(target, 'bilibili')
    changed(target, 'youtube')
    changed(target, 'constructor')
    changed(target, undefined)
    expect(seen).toEqual(['netease', 'bili'])

    stop()
    changed(target, 'netease')
    expect(seen).toEqual(['netease', 'bili'])
  })

  it('ignores broadcasts that keep the same account', () => {
    const target = new EventTarget()
    const seen: string[] = []
    subscribePlayHistoryAccountChanges(platform => seen.push(platform), target)

    // 补齐账号资料、导入不含账号的配置
    changed(target, 'netease', false)
    changed(target, 'bilibili', false)
    changed(target, 'netease', true)
    expect(seen).toEqual(['netease'])
  })
})
