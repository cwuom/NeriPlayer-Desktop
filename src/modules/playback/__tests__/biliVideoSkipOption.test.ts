import { describe, expect, it } from 'vitest'
import { selectBiliVideoSkipOption } from '@/modules/playback/biliVideoSkip'

const option = (cid: number, label: string) => ({ bvid: 'BV1test', cid, label, durationMs: 60_000 })
const options = [option(101, 'Full video title'), option(102, ' 第二首 '), option(103, 'P3')]
const track = (extra: Record<string, unknown> = {}) => ({ id: 'bilibili:BV1test', title: 'Full video title', album: '', ...extra })

// 移植自 Android BiliSongResolverTest：没存 cid 时按歌名挑分 P，存了 cid 只认 cid
describe('selectBiliVideoSkipOption', () => {
  it('picks the page named like the song, the original Android name first', () => {
    expect(selectBiliVideoSkipOption(options, track({ title: ' 第二首 ' }))?.cid).toBe(102)
    expect(selectBiliVideoSkipOption(options, track({ syncPayload: { name: '第二首' } }))?.cid).toBe(102)
  })

  it('falls back to the first page when no page carries the song name', () => {
    expect(selectBiliVideoSkipOption(options, track({ title: 'Another song' }))?.cid).toBe(101)
    expect(selectBiliVideoSkipOption(options, track({ title: '' }))?.cid).toBe(101)
    expect(selectBiliVideoSkipOption([], track())).toBeUndefined()
  })

  it('a stored cid wins over the song name and never falls back to another page', () => {
    expect(selectBiliVideoSkipOption(options, track({ album: 'Bilibili|103|BV1test' }))?.cid).toBe(103)
    expect(selectBiliVideoSkipOption(options, track({ album: 'Bilibili|999|BV1test' }))).toBeUndefined()
  })
})
