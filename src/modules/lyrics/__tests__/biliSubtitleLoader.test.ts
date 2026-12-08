import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { TrackInfo } from '@/types/track'

const calls = vi.hoisted(() => [] as Array<[string, Record<string, unknown> | undefined]>)

// 后端按歌名把同一个 BV 解析到不同分 P：分 P 名就是歌名，cid 跟着分 P 走
vi.mock('@tauri-apps/api/core', () => ({
  invoke: async (command: string, args?: Record<string, unknown>) => {
    calls.push([command, args])
    if (command === 'get_bili_subtitle_tracks') {
      const title = String((args?.hints as { title?: string } | undefined)?.title ?? '')
      const cid = Number(args?.cid) || (title === 'Part two' ? 22 : 11)
      return {
        bvid: 'BV1xx411c7mD', cid, loginRequired: false,
        subtitle: { subtitles: [{ id: cid, lan: 'zh-CN', lan_doc: '中文', subtitle_url: `//aisubtitle.hdslb.com/bfs/subtitle/${cid}.json` }] },
      }
    }
    if (command === 'get_bili_subtitle_payload') {
      const cid = /\/(\d+)\.json$/.exec(String(args?.url))?.[1]
      return { body: [{ from: 1, to: 2, content: `part ${cid}` }] }
    }
    throw new Error(`unexpected ${command}`)
  },
}))

import { invalidateBiliSubtitleCache, loadBiliSubtitleLyrics, loadBiliSubtitleTracks } from '../biliSubtitleLoader'

const part = (name: string, syncPayload: Record<string, unknown> = {}): TrackInfo => ({
  id: 'bilibili:BV1xx411c7mD', title: name, artist: 'UP', album: 'Bilibili',
  durationMs: 180_000, coverUrl: '', audioUrl: '', source: 'bilibili', syncPayload: { name, audioId: '170001', ...syncPayload },
})
const preferences = { enabled: true, language: '', aiFallback: true }
const trackRequests = () => calls.filter(([command]) => command === 'get_bili_subtitle_tracks').length

describe('Bilibili subtitle loader caches', () => {
  beforeEach(() => {
    invalidateBiliSubtitleCache()
    calls.length = 0
  })

  it('keeps parts resolved by song name apart when the cid is not stored', async () => {
    expect((await loadBiliSubtitleTracks(part('Part one'))).cid).toBe(11)
    expect((await loadBiliSubtitleTracks(part('Part two'))).cid).toBe(22)
    expect((await loadBiliSubtitleTracks(part('Part one'))).cid).toBe(11)
    expect(trackRequests()).toBe(2)

    const [first, second] = await Promise.all([
      loadBiliSubtitleLyrics(part('Part one'), preferences),
      loadBiliSubtitleLyrics(part('Part two'), preferences),
    ])
    expect(first.lines.map(line => line.text)).toEqual(['part 11'])
    expect(second.lines.map(line => line.text)).toEqual(['part 22'])
  })

  it('shares one cache entry across song names once the cid is stored', async () => {
    await loadBiliSubtitleTracks(part('Part one', { subAudioId: 22 }))
    expect((await loadBiliSubtitleTracks(part('Renamed', { subAudioId: 22 }))).cid).toBe(22)
    expect(trackRequests()).toBe(1)
  })
})
