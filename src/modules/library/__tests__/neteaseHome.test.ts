import { describe, expect, it } from 'vitest'
import { BILI_SHELF_BLOCK, insertBiliShelf } from '../neteaseHome'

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
