import { describe, expect, it } from 'vitest'
import { buildHomeBlocks, packHomeRows, type HomeSectionShape } from '../homeBlocks'
import {
  HOME_SECTION_GROUPS, defaultHomeLayout, dropHomeSection, homeChildGroup, homeGroupOrder, isDefaultHomeLayout,
  moveHomeSection, normalizeHomeLayout, setHomeSectionVisible, visibleHomeSections, type HomeLayout,
} from '../homeLayout'

const layout = (overrides: Partial<HomeLayout> = {}): HomeLayout => ({ order: {}, hidden: [], ...overrides })

describe('home layout order', () => {
  // 与 Android HomeSectionOrderTest 的 parseOrderKeepsUserOrderAndAppendsMissing 等同一组规则
  it('keeps the saved order and appends missing sections', () => {
    const saved = normalizeHomeLayout({ order: { domestic: ['trending', 'radar'] }, hidden: [] })
    expect(homeGroupOrder(saved, 'domestic')).toEqual(['trending', 'radar', 'continue', 'recommended', 'bilibili', 'library'])
  })

  it('drops unknown ids and stores nothing when the result is the default order', () => {
    const saved = normalizeHomeLayout({ order: { trending: ['nope', 7, 'top_soaring'], unknown: ['x'] }, hidden: ['nope'] })
    expect(saved).toEqual({ order: {}, hidden: [] })
  })

  it('falls back to the defaults for damaged values', () => {
    for (const value of [undefined, null, 'radar', 3]) expect(normalizeHomeLayout(value)).toEqual(defaultHomeLayout())
    expect(normalizeHomeLayout({ order: 'radar', hidden: 'radar' })).toEqual(defaultHomeLayout())
    expect(isDefaultHomeLayout(normalizeHomeLayout({}))).toBe(true)
  })

  it('normalizes to the same text whatever the key order was', () => {
    const left = normalizeHomeLayout({ order: { trending: ['top_new'], domestic: ['library'] }, hidden: ['recent', 'radar'] })
    const right = normalizeHomeLayout({ hidden: ['radar', 'recent'], order: { domestic: ['library'], trending: ['top_new'] } })
    expect(JSON.stringify(left)).toBe(JSON.stringify(right))
  })

  it('moves a section and forgets the order once it is back to default', () => {
    const moved = moveHomeSection(layout(), 'trending', 'top_new', 0)!
    expect(homeGroupOrder(moved, 'trending')[0]).toBe('top_new')
    expect(moveHomeSection(moved, 'trending', 'top_new', 3)!.order).toEqual({})
    expect(moveHomeSection(layout(), 'trending', 'top_new', 9)).toBeNull()
    expect(moveHomeSection(layout(), 'trending', 'missing', 0)).toBeNull()
  })

  it('drops a section next to another one', () => {
    const order = (next: HomeLayout | null) => homeGroupOrder(next!, 'trending')
    expect(order(dropHomeSection(layout(), 'trending', 'top_soaring', 'top_new', 'after')))
      .toEqual(['personalized_new_songs', 'top_hot', 'top_new', 'top_soaring'])
    expect(order(dropHomeSection(layout(), 'trending', 'top_new', 'personalized_new_songs', 'before')))
      .toEqual(['top_soaring', 'top_new', 'personalized_new_songs', 'top_hot'])
    expect(dropHomeSection(layout(), 'trending', 'top_new', 'top_hot', 'after')).toBeNull()
    expect(dropHomeSection(layout(), 'trending', 'top_new', 'radar', 'after')).toBeNull()
  })
})

describe('home layout visibility', () => {
  it('hides and shows sections without touching the order', () => {
    const hidden = setHomeSectionVisible(layout({ order: { trending: ['top_new', 'top_hot'] } }), 'top_hot', false)
    expect(visibleHomeSections(hidden, 'trending')).toEqual(['top_new', 'top_soaring', 'personalized_new_songs'])
    expect(setHomeSectionVisible(hidden, 'top_hot', true).hidden).toEqual([])
  })

  it('shows every section by default', () => {
    expect(isDefaultHomeLayout(layout())).toBe(true)
    expect(isDefaultHomeLayout(setHomeSectionVisible(layout(), 'my_playlists', false))).toBe(false)
  })

  it('knows which sections have children', () => {
    expect(homeChildGroup('radar')).toBe('radar')
    expect(homeChildGroup('daily_recommend')).toBeNull()
    expect(homeChildGroup('domestic')).toBeNull()
    // 「继续播放」本身就是一排歌单，下面没有小栏目
    for (const major of HOME_SECTION_GROUPS.domestic) expect(homeChildGroup(major)).toBe(major === 'continue' ? null : major)
  })
})

describe('home blocks', () => {
  const shapes: Record<string, HomeSectionShape> = {
    private_fm: 'feature', daily_recommend: 'feature', radar_playlists: 'shelf', personalized: 'shelf', bili_favorites: null, continue: null,
  }
  const shapeOf = (id: string): HomeSectionShape => id in shapes ? shapes[id] : 'songs'

  it('pairs feature cards and song lists with their neighbours and leaves shelves alone', () => {
    expect(packHomeRows(HOME_SECTION_GROUPS.radar, shapeOf)).toEqual([
      { key: 'private_fm', shape: 'feature', sections: ['private_fm', 'daily_recommend'] },
      { key: 'personal_radar', shape: 'songs', sections: ['personal_radar'] },
      { key: 'radar_playlists', shape: 'shelf', sections: ['radar_playlists'] },
    ])
  })

  it('joins lists across a section that is not shown', () => {
    expect(packHomeRows(['recent', 'bili_favorites', 'local_music'], shapeOf)[0].sections).toEqual(['recent', 'local_music'])
  })

  it('follows the user order and never mixes lists of two major sections', () => {
    const custom = normalizeHomeLayout({ order: { domestic: ['bilibili', 'trending'] }, hidden: ['radar', 'recommended', 'library', 'top_hot'] })
    expect(buildHomeBlocks(custom, 'domestic', shapeOf).map(block => block.sections)).toEqual([
      ['bili_music_rank', 'bili_music_hot'],
      ['top_soaring', 'personalized_new_songs', 'top_new'],
    ])
  })

  it('lets a mod put the big sections in another order', () => {
    const plain = buildHomeBlocks(layout(), 'domestic', () => 'shelf').map(block => block.key)
    const turned = buildHomeBlocks(layout(), 'domestic', () => 'shelf', undefined, majors => majors.filter(id => id === 'library')).map(block => block.key)
    expect(turned.length).toBeGreaterThan(0)
    expect(turned).toEqual(plain.slice(-turned.length))
  })

  it('uses the sections the feed actually returned', () => {
    const blocks = buildHomeBlocks(layout({ hidden: ['library', 'youtube_daily'] }), 'international', shapeOf,
      major => major === 'feed' ? ['shelf-a', 'personalized'] : null)
    expect(blocks.map(block => block.sections)).toEqual([['youtube_guess'], ['shelf-a'], ['personalized']])
  })
})
