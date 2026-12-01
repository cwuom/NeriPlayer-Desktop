import { describe, expect, it } from 'vitest'
import { biliLibraryCategoryOf, biliPlaylistKindOf, parseBiliLibraryPlaylists } from '../biliLibraryPlaylists'

describe('parseBiliLibraryPlaylists', () => {
  it('tags created folders, subscribed folders and collections', () => {
    const items = parseBiliLibraryPlaylists({
      data: {
        list: [{ id: 1, title: 'Mine', cover: 'http://i0.hdslb.com/a.jpg', media_count: 2, mid: 9, fid: 3 }],
        collected: [
          { id: 2, title: 'Theirs', media_count: 3, upper: { mid: 5, name: 'UP' } },
          { id: 3, name: 'Season', total: 7, type: 21, cover: '//i0.hdslb.com/s.jpg', upper: { mid: 6 } },
        ],
      },
    }, '9')
    expect(items).toEqual([
      { id: 1, name: 'Mine', coverUrl: 'https://i0.hdslb.com/a.jpg', trackCount: 2, kind: 'CREATED_FAVORITE', mid: '9', fid: '3' },
      { id: 2, name: 'Theirs', coverUrl: '', trackCount: 3, kind: 'COLLECTED_FAVORITE', mid: '5', uploader: 'UP' },
      { id: 3, name: 'Season', coverUrl: 'https://i0.hdslb.com/s.jpg', trackCount: 7, kind: 'COLLECTION', mid: '6', uploader: '6' },
    ])
  })

  it('drops invalid, untitled and duplicated entries', () => {
    const items = parseBiliLibraryPlaylists({
      data: {
        list: [{ id: 1, title: 'A' }, { id: 1, title: 'A again' }, { id: 0, title: 'Zero' }, { id: 4, title: ' ' }],
        collected: [{ id: 5, title: 'Expired', state: 1 }],
      },
    })
    expect(items.map(i => i.id)).toEqual([1])
  })

  it('treats cached entries without kind as created folders', () => {
    expect(biliPlaylistKindOf({})).toBe('CREATED_FAVORITE')
    expect(biliLibraryCategoryOf({})).toBe('favorites')
    expect(biliLibraryCategoryOf({ kind: 'COLLECTED_FAVORITE' })).toBe('favorites')
    expect(biliLibraryCategoryOf({ kind: 'SERIES' })).toBe('collections')
  })
})
