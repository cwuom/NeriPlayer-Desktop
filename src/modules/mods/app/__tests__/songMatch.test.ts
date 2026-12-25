import { describe, expect, it } from 'vitest'
import { bestMatch, closestSong, matchScore, splitArtists, titleCore } from '../songMatch'

const song = (title: string, artist: string, durationMs = 0) => ({ title, artist, album: '', durationMs })

describe('matching a song', () => {
  it('finds the same song at once and needs no second search', async () => {
    const queries: string[] = []
    const found = await bestMatch(song('晴天', '周杰伦', 200_000), async (query) => {
      queries.push(query)
      return [song('晴天 (Live)', '周杰伦', 200_000), song('晴天', '周杰伦', 200_000), song('晴天', '别人', 200_000)]
    })
    expect(found?.song).toMatchObject({ title: '晴天', artist: '周杰伦' })
    expect(found?.sure).toBe(true)
    expect(queries).toEqual(['晴天 周杰伦'])
  })

  it('repeats an uncertain search with a plainer query', async () => {
    const queries: string[] = []
    const found = await bestMatch(song('晴天 (2003 Remaster)', '周杰伦 / Someone'), async (query) => {
      queries.push(query)
      return query.includes('Remaster') ? [] : [song('晴天', '周杰伦', 200_000)]
    })
    expect(queries).toHaveLength(2)
    expect(found?.song.title).toBe('晴天')
  })

  it('trusts an artist named in a video title over the uploader', async () => {
    const found = await bestMatch(song('周杰伦 - 晴天', '音乐搬运工'), async () => [song('晴天', '周杰伦', 200_000)])
    expect(found?.sure).toBe(true)
  })

  it('does not call another song a match', async () => {
    expect(await bestMatch(song('晴天', '周杰伦'), async () => [song('Completely Different', 'Nobody')])).toBeNull()
    expect(await bestMatch(song('晴天', '周杰伦'), async () => [])).toBeNull()
  })

  it('reads a line that has the artist right behind the title', () => {
    const wanted = song('晴天周杰伦', '', 200_000)
    expect(matchScore(wanted, song('晴天', '周杰伦', 200_000))).toBeGreaterThan(matchScore(wanted, song('晴天', '孙燕姿', 200_000)))
    expect(matchScore(song('a', ''), song('b', ''))).toBeLessThan(20)
    // 错一个字还是同一首歌，也还是同一个人
    expect(matchScore(song('Shape of Yuo', 'Ed Sheerann'), song('Shape of You', 'Ed Sheeran'))).toBeGreaterThan(50)
  })

  it('names the closest of several songs by its position', () => {
    const wanted = song('晴天', '周杰伦', 200_000)
    expect(closestSong(wanted, [song('雨天', '孙燕姿'), song('晴天', '周杰伦', 201_000)])).toMatchObject({ index: 1, sure: true })
    expect(closestSong(wanted, [song('晴天', '翻唱的人')])?.sure).toBe(false)
    expect(closestSong(wanted, [])).toBeNull()
    expect(closestSong(wanted, [song('Other', 'Nobody')])).toBeNull()
  })

  it('is never sure about another version of the song', () => {
    const wanted = song('晴天', '周杰伦', 200_000)
    for (const title of ['晴天 (Live)', '晴天 (DJ 版)', '晴天 - 抖音版', '晴天 伴奏', '晴天 (女声版)']) {
      expect(matchScore(wanted, song(title, '周杰伦', 200_000))).toBeLessThan(70)
    }
    expect(matchScore(wanted, song('晴天 (完整版)', '周杰伦', 200_000))).toBeGreaterThanOrEqual(70)
    expect(matchScore(song('Alive', 'Sia'), song('Alive', 'Sia'))).toBe(100)
  })

  it('reads traditional characters and joined artists', () => {
    expect(matchScore(song('愛情轉移', '陳奕迅'), song('爱情转移', '陈奕迅'))).toBe(100)
    expect(splitArtists('A feat. B、C (Live)')).toEqual(['a', 'b', 'c'])
    expect(titleCore('Song (Live) - Remix feat. X')).toBe('song')
    expect(matchScore(song('晴天 周杰伦', ''), song('晴天', '周杰伦'))).toBeGreaterThanOrEqual(96)
  })

  it('gives less when the length differs a lot', () => {
    const wanted = song('Song', 'Singer', 200_000)
    const scores = [200_000, 206_000, 212_000, 225_000, 300_000].map(ms => matchScore({ ...wanted, title: 'Song A B' }, song('Song A C', 'Singer', ms)))
    expect([...scores].sort((a, b) => b - a)).toEqual(scores)
    expect(matchScore({ ...wanted, album: 'X' }, { ...song('Other name', 'Singer', 0), album: 'x' }))
      .toBeGreaterThan(matchScore(wanted, song('Other name', 'Singer', 0)))
  })
})
