import { beforeEach, describe, expect, it, vi } from 'vitest'
import {
  buildEncyclopediaSections,
  encyclopediaArtistCounts,
  fetchNeteaseSongEncyclopedia,
  formatEncyclopediaDate,
  type SongEncyclopedia,
} from '../songEncyclopedia'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

function encyclopedia(patch: Partial<SongEncyclopedia> = {}): SongEncyclopedia {
  return {
    songId: 186016,
    musicInfo: { genres: ['流行-华语流行'], tags: ['思念', '浪漫'], language: '国语', bpm: 61 },
    awards: [{ title: '第2届网易云音乐原创盛典', detail: '获 年度十大歌曲' }, { title: '收录', detail: null }],
    appearances: ['综艺《舞蹈风暴 第一季》插曲'],
    credits: {
      lyricists: ['米果'],
      composers: ['Terence Teo'],
      arrangers: [],
      producers: [' '],
      otherRoles: [{ role: '混音', names: ['周天澈', '某人'] }],
    },
    albumId: 7255,
    albumName: '起风了',
    albumPicUrl: null,
    albumCompany: '哇唧唧哇',
    publishTimeMs: new Date(2018, 6, 2, 12).getTime(),
    artist: { artistId: 12138269, name: '买辣椒也用券', picUrl: null, briefDesc: null, albumSize: 10, musicSize: 50 },
    ...patch,
  }
}

const track = { title: '起风了', artist: '买辣椒也用券', album: '本地专辑名' }

describe('netease song encyclopedia', () => {
  beforeEach(() => invoke.mockReset())

  it('asks the backend by numeric song id', async () => {
    invoke.mockResolvedValue(null)
    await expect(fetchNeteaseSongEncyclopedia('186016')).resolves.toBeNull()
    expect(invoke).toHaveBeenCalledWith('get_netease_song_encyclopedia', { songId: 186016 })
  })

  it('formats the release date as a local calendar day', () => {
    expect(formatEncyclopediaDate(new Date(2018, 6, 2, 23, 59).getTime())).toBe('2018-07-02')
  })

  it('orders the sections like Android and fills every row from the response', () => {
    const sections = buildEncyclopediaSections(encyclopedia(), track)

    expect(sections.map(section => section.id)).toEqual(['detail', 'artist', 'basic', 'music', 'credits', 'awards'])
    expect(sections[0].rows).toEqual([
      { labelKey: 'player.encyclopedia_genres', value: '流行-华语流行' },
      { labelKey: 'player.encyclopedia_language', value: '国语' },
      { labelKey: 'player.encyclopedia_bpm', value: '61' },
      { labelKey: 'player.track_detail_album', value: '起风了' },
      { labelKey: 'player.encyclopedia_publish_date', value: '2018-07-02' },
      { labelKey: 'player.encyclopedia_company', value: '哇唧唧哇' },
    ])
    expect(sections[2].rows.map(row => row.value)).toEqual(['起风了', '买辣椒也用券'])
    expect(sections[3].rows).toEqual([{ labelKey: 'player.encyclopedia_tags', value: '思念 / 浪漫' }])
    expect(sections[4].rows).toEqual([
      { labelKey: 'player.encyclopedia_lyricist', value: '米果' },
      { labelKey: 'player.encyclopedia_composer', value: 'Terence Teo' },
      { label: '混音', value: '周天澈 / 某人' },
    ])
    expect(sections[5].rows).toEqual([
      { value: '第2届网易云音乐原创盛典', detail: '获 年度十大歌曲' },
      { value: '收录' },
      { labelKey: 'player.encyclopedia_appearance', value: '综艺《舞蹈风暴 第一季》插曲' },
    ])
  })

  it('hides sections the API left empty instead of inventing values', () => {
    const sections = buildEncyclopediaSections(encyclopedia({
      musicInfo: { genres: [], tags: [], language: null, bpm: 0 },
      awards: [],
      appearances: [],
      credits: null,
      albumName: null,
      albumCompany: null,
      publishTimeMs: null,
      artist: null,
    }), { title: '歌', artist: '', album: '' })

    expect(sections.map(section => section.id)).toEqual(['basic'])
    expect(sections[0].rows).toEqual([{ labelKey: 'player.track_detail_title', value: '歌' }])
  })

  it('falls back to the track album only when the API has none', () => {
    const [detail] = buildEncyclopediaSections(encyclopedia({ albumName: null }), track)
    expect(detail.rows.find(row => row.labelKey === 'player.track_detail_album')?.value).toBe('本地专辑名')
  })

  it('shows artist counts only when both are known', () => {
    const artist = encyclopedia().artist!
    expect(encyclopediaArtistCounts(artist)).toEqual({ albums: 10, songs: 50 })
    expect(encyclopediaArtistCounts({ ...artist, albumSize: 0, musicSize: 0 })).toEqual({ albums: 0, songs: 0 })
    expect(encyclopediaArtistCounts({ ...artist, musicSize: null })).toBeNull()
  })
})
