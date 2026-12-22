import { describe, expect, it } from 'vitest'
import { BILI_SHELF_BLOCK, NETEASE_HOME_SECTIONS, homeSectionMoreRoute, insertBiliShelf, normalizeHomeSection } from '../neteaseHome'

const keys = (blocks: Array<{ key: string }>) => blocks.map(block => block.key)
const blocks = (...items: string[]) => items.map(key => ({ key }))

describe('insertBiliShelf', () => {
  it('keeps the Bilibili favorites right after the new song chart', () => {
    expect(keys(insertBiliShelf(blocks('personal_radar', 'top_hot+top_new', 'personalized'))))
      .toEqual(['personal_radar', 'top_hot+top_new', BILI_SHELF_BLOCK, 'personalized'])
    expect(keys(insertBiliShelf(blocks('top_soaring', 'top_new', 'personalized'))))
      .toEqual(['top_soaring', 'top_new', BILI_SHELF_BLOCK, 'personalized'])
  })

  it('stays on the page when the new song chart is hidden by risk control', () => {
    expect(keys(insertBiliShelf(blocks('personal_radar', 'top_hot', 'personalized'))))
      .toEqual(['personal_radar', 'top_hot', BILI_SHELF_BLOCK, 'personalized'])
    expect(keys(insertBiliShelf(blocks('personal_radar', 'personalized'))))
      .toEqual(['personal_radar', BILI_SHELF_BLOCK, 'personalized'])
    // 新歌榜和它前面的分区都不显示时排在最前
    expect(keys(insertBiliShelf(blocks('personalized', 'hot_playlists'))))
      .toEqual([BILI_SHELF_BLOCK, 'personalized', 'hot_playlists'])
    expect(insertBiliShelf([])).toEqual([{ key: BILI_SHELF_BLOCK, biliShelf: true }])
  })
})

describe('home section "more"', () => {
  it('opens the playlist behind charts and the personal radar', () => {
    expect(homeSectionMoreRoute('personal_radar')).toEqual({ name: 'netease-playlist', params: { id: '3136952023' } })
    expect(homeSectionMoreRoute('top_hot')).toEqual({ name: 'netease-playlist', params: { id: '3778678' } })
  })

  it('opens the full list for the rest, except radar playlists which are all shown already', () => {
    expect(homeSectionMoreRoute('daily_recommend')).toEqual({ name: 'netease-home-list', params: { source: 'daily_recommend' } })
    expect(NETEASE_HOME_SECTIONS.filter(section => !homeSectionMoreRoute(section.key)).map(section => section.key)).toEqual(['radar_playlists'])
  })

  it('keeps 30 items on the home page and more in the full list', () => {
    const raw = { code: 200, result: Array.from({ length: 120 }, (_, index) => ({ id: index + 1, name: `list ${index}` })) }
    expect(normalizeHomeSection(raw, 'playlists').playlists).toHaveLength(30)
    expect(normalizeHomeSection(raw, 'playlists', 100).playlists).toHaveLength(100)
  })

  it('reads roaming songs, whose list is data itself with full field names', () => {
    const raw = {
      code: 200,
      data: [{ id: 7, name: 'Song', artists: [{ name: 'A' }, { name: 'B' }], album: { name: 'Album', picUrl: 'http://p1.music.126.net/x.jpg' }, duration: 1234 }],
    }
    expect(normalizeHomeSection(raw, 'songs').songs).toEqual([
      expect.objectContaining({ id: 'netease:7', title: 'Song', artist: 'A / B', album: 'Album', durationMs: 1234 }),
    ])
  })
})
