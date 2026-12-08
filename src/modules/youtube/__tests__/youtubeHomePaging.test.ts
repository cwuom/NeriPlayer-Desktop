import { describe, expect, it } from 'vitest'
import type { HomeFeedItem, HomeFeedShelf } from '@/modules/youtube/youtubeHomeLayout'
import {
  appendYoutubeHomeShelves, toYoutubeHomePage, youtubeHomeRequestIdentity, type YoutubeHomeCursor,
} from '@/modules/youtube/youtubeHomePaging'

const EN = { hl: 'en', gl: 'US' }
const JA = { hl: 'ja', gl: 'JP' }

function continuation(token: string) {
  return { continuationItemRenderer: { continuationEndpoint: { continuationCommand: { token } } } }
}

function songRow(videoId: string, title: string) {
  return { musicResponsiveListItemRenderer: {
    playlistItemData: { videoId },
    flexColumns: [{ musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: title }] } } }],
  } }
}

function shelf(contents: unknown[], title = 'Mixes') {
  return { musicShelfRenderer: { title: { simpleText: title }, contents } }
}

function browseTab(...sections: unknown[]) {
  return { contents: { singleColumnBrowseResultsRenderer: { tabs: [{ tabRenderer: { content: { sectionListRenderer: { contents: sections } } } }] } } }
}

function append(...items: unknown[]) {
  return { onResponseReceivedActions: [{ appendContinuationItemsAction: { continuationItems: items } }] }
}

const videoIds = (page: { shelves: HomeFeedShelf[] }) => page.shelves.map(item => item.items.map(entry => entry.videoId))

describe('YouTube home paging', () => {
  // 移植 Android guest home preserves the next page locale and stops on a repeated token
  it('keeps the locale of the first page and stops on a repeated page token', () => {
    const first = toYoutubeHomePage(browseTab(shelf([songRow('song-1', 'First')], 'Songs'), continuation('page2')), JA, null)
    expect(videoIds(first)).toEqual([['song-1']])
    expect(first.next).toMatchObject({ token: 'page2', locale: JA, visitedTokens: ['page2'] })

    const second = toYoutubeHomePage(append(shelf([songRow('song-2', 'Second')], 'Songs'), continuation('page2')), JA, first.next)
    expect(videoIds(second)).toEqual([['song-2']])
    expect(second.next).toBeNull()
  })

  it('records the locale the backend actually used for later pages', () => {
    const first = toYoutubeHomePage(browseTab(shelf([songRow('a', 'A')]), continuation('next')), EN, null)
    const fallback = toYoutubeHomePage(append(shelf([songRow('b', 'B')]), continuation('later')), JA, first.next)
    expect(fallback.next?.locale).toEqual(JA)
  })

  // 移植 Android home publishes each browse page and then fills each same named shelf independently
  it('walks every page first and then fills each shelf with its own continuation', () => {
    const shared = continuation('shared')
    const firstPage = toYoutubeHomePage(browseTab(shelf([shared]), shelf([songRow('b', 'Second shelf'), shared]), shared), EN, null)
    const [first, second] = firstPage.shelves
    expect(first.items).toEqual([])
    expect(second.items.map(item => item.videoId)).toEqual(['b'])
    expect(first.title).toBe(second.title)
    expect(first.continuationKey).toBeTruthy()
    expect(first.continuationKey).not.toBe(second.continuationKey)
    const top = firstPage.next!
    expect(top.activeShelf).toBeUndefined()
    expect(top.token).toBe('shared')

    const topPage = toYoutubeHomePage(append(shelf([songRow('c', 'Third shelf')]), shared), EN, top)
    expect(videoIds(topPage)).toEqual([['c']])
    expect(topPage.shelves[0].continuationKey).toBeUndefined()
    const firstShelf = topPage.next!
    expect([firstShelf.activeShelf?.key, firstShelf.token]).toEqual([first.continuationKey, 'shared'])
    expect(youtubeHomeRequestIdentity(firstShelf)).not.toBe(youtubeHomeRequestIdentity(top))

    const gridPage = toYoutubeHomePage(
      { continuationContents: { gridContinuation: { items: [songRow('a', 'First shelf'), continuation('grid-next')] } } }, EN, firstShelf,
    )
    expect(gridPage.shelves).toEqual([{ title: 'Mixes', items: [expect.objectContaining({ videoId: 'a' })], continuationKey: first.continuationKey }])
    const actionPage = toYoutubeHomePage(append(songRow('a2', 'First followup'), continuation('grid-next')), EN, gridPage.next)
    expect(actionPage.shelves[0].continuationKey).toBe(first.continuationKey)
    expect(videoIds(actionPage)).toEqual([['a2']])

    const secondShelf = actionPage.next!
    expect([secondShelf.activeShelf?.key, secondShelf.token]).toEqual([second.continuationKey, 'shared'])
    const end = toYoutubeHomePage(
      { continuationContents: { musicCarouselShelfContinuation: { contents: [songRow('b2', 'Second followup')] } } }, EN, secondShelf,
    )
    expect(end.shelves[0].continuationKey).toBe(second.continuationKey)
    expect(videoIds(end)).toEqual([['b2']])
    expect(end.next).toBeNull()
  })

  it('numbers shelves across pages so continuation keys stay unique', () => {
    const first = toYoutubeHomePage(browseTab(shelf([songRow('a', 'A'), continuation('s1')]), continuation('page2')), EN, null)
    const second = toYoutubeHomePage(append(shelf([songRow('b', 'B'), continuation('s2')]), continuation('page3')), EN, first.next)
    expect(first.shelves[0].continuationKey).toBe('shelf-0')
    expect(second.shelves[0].continuationKey).toBe('shelf-1')
    expect(second.next?.pendingShelves.map(item => item.key)).toEqual(['shelf-0', 'shelf-1'])
  })

  it('drops duplicate cards within one page', () => {
    const page = toYoutubeHomePage(browseTab(shelf([songRow('a', 'A'), songRow('a', 'A'), songRow('a', 'Other title')])), EN, null)
    expect(page.shelves[0].items.map(item => item.title)).toEqual(['A', 'Other title'])
    expect(page.next).toBeNull()
  })
})

function item(videoId: string, browseId = ''): HomeFeedItem {
  return { title: videoId || browseId, subtitle: '', coverUrl: '', videoId: videoId || undefined, browseId: browseId || undefined }
}

describe('appendYoutubeHomeShelves', () => {
  it('merges keyed shelves in place and appends new ones in order', () => {
    const current: HomeFeedShelf[] = [
      { title: 'Mixes', items: [item('a')], continuationKey: 'shelf-0' },
      { title: 'Mixes', items: [item('b')], continuationKey: 'shelf-1' },
    ]
    const merged = appendYoutubeHomeShelves(current, [
      { title: 'Mixes', items: [item('a'), item('a2')], continuationKey: 'shelf-0' },
      { title: 'New', items: [item('n')], continuationKey: 'shelf-2' },
    ])
    expect(merged.map(shelf => shelf.items.map(entry => entry.videoId))).toEqual([['a', 'a2'], ['b'], ['n']])
    expect(current[0].items).toHaveLength(1)
  })

  it('appends unkeyed shelves without the cards already shown under the same title', () => {
    const current: HomeFeedShelf[] = [{ title: 'Songs', items: [item('a'), item('', 'VLmix')] }]
    const merged = appendYoutubeHomeShelves(current, [
      { title: 'Songs', items: [item('a'), item('b'), item('b')] },
      { title: 'Songs', items: [item('', 'VLmix')] },
      { title: 'Other', items: [item('a')] },
    ])
    expect(merged.map(shelf => [shelf.title, shelf.items.map(entry => entry.videoId ?? entry.browseId)])).toEqual([
      ['Songs', ['a', 'VLmix']], ['Songs', ['b']], ['Other', ['a']],
    ])
  })
})

describe('youtubeHomeRequestIdentity', () => {
  it('separates a page continuation from the same token used for a shelf', () => {
    const base: YoutubeHomeCursor = { token: 't', locale: EN, visitedTokens: ['t'], pendingShelves: [], nextShelfIndex: 0 }
    const shelfCursor = { ...base, activeShelf: { key: 'shelf-0', title: 'Mixes', token: 't', visitedTokens: ['t'] } }
    expect(youtubeHomeRequestIdentity(base)).not.toBe(youtubeHomeRequestIdentity(shelfCursor))
    expect(youtubeHomeRequestIdentity(shelfCursor)).toBe(youtubeHomeRequestIdentity({ ...shelfCursor, visitedTokens: [] }))
  })
})
