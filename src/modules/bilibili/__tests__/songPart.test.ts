import { describe, expect, it } from 'vitest'
import { claimQueuedCopies } from '@/modules/bilibili/songPart'
import type { TrackInfo } from '@/types/track'

const video = (part?: string) => ({
  id: 'bilibili:BV1', title: part ?? 'video', source: 'bilibili',
  syncPayload: part ? { channelId: 'bilibili', audioId: 'BV1', subAudioId: part } : undefined,
}) as TrackInfo

describe('claimQueuedCopies', () => {
  it('leaves a named part alone when the queue also holds the unnamed video', () => {
    const queue = [video('102'), video()]
    const picked = video()
    expect(claimQueuedCopies(queue, [picked]).get(picked)).toBe(1)
  })

  it('takes a named part for the unnamed video when there is no other copy', () => {
    const picked = video()
    expect(claimQueuedCopies([video('102')], [picked]).get(picked)).toBe(0)
  })
})
