import { describe, expect, it } from 'vitest'
import { neteaseAddedTimes } from '../playlistImport'

describe('NetEase added times', () => {
  it('reads the time of every song and skips the ones without a usable time', () => {
    expect(neteaseAddedTimes({
      trackIds: [{ id: 1, at: 1_744_073_379_863 }, { id: 2, at: 0 }, { id: 3 }, { id: 4, at: 'x' }, null],
    })).toEqual({ 'netease:1': 1_744_073_379_863 })
    expect(neteaseAddedTimes(undefined)).toEqual({})
  })
})
