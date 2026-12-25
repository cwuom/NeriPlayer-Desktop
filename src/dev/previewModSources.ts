// 浏览器预览里示例音源的内容：搜索、推荐、歌单、专辑和歌手都能点，歌单还能改。歌名、人名都是编的
type Fields = Record<string, unknown>

const PREVIEW_SOURCE = 'com.example.music'
const PAGE = 12
/** 封面要写在联网名单里才显示，地址里有数字的每次都是同一张 */
const cover = (index: number): string => `https://music.example.com/${index}.jpg`

const TITLES = ['雨停以后', '七点的电车', '绿色台灯', '慢一点的夏天', '海边便利店', '第三个路口', '纸飞机备忘录', '晚安频率', '把窗打开', '南方来信', '十二楼的风', '早班船']
const SINGERS = ['林间小屋', '周末乐队', 'North Pier', '白桥', '阿苔', '小城收音机']
const pick = (list: readonly string[], index: number): string => list[index % list.length]
const range = <T>(count: number, make: (index: number) => T): T[] => Array.from({ length: count }, (_, index) => make(index))

const singer = (index: number): Fields => ({ id: `artist-${index % SINGERS.length}`, name: pick(SINGERS, index) })

function song(index: number): Fields {
  const extra: Fields[] = [{ badges: [{ text: '会员', tone: 'tertiary' }] }, {}, { badges: [{ text: '录音室', tone: 'primary' }, { text: '新' }] }, {}, {}, { disabled: '这首歌在这个地区还不能听' }, {}]
  return {
    id: `song-${index}`, title: pick(TITLES, index), artists: [singer(index)], album: `${pick(TITLES, index + 3)}`,
    durationMs: 168_000 + index % 9 * 11_000, coverUrl: cover(index), ...extra[index % extra.length],
  }
}

const album = (index: number): Fields => ({
  id: `album-${index}`, title: `${pick(TITLES, index + 2)}`, artists: [singer(index)], coverUrl: cover(index + 40), songCount: 10, date: `${2018 + index % 8}`,
})
const artist = (index: number): Fields => ({ ...singer(index), coverUrl: cover(index % SINGERS.length + 60), detail: `${3 + index % 5} 张专辑` })
const shared = (index: number): Fields => ({
  id: `list-${index}`, title: `${pick(TITLES, index)}精选`, coverUrl: cover(index + 80), songCount: 36, editable: false, creator: pick(SINGERS, index), playCount: 12_800 * (index + 1),
})

let mine: Fields[] = [
  { id: 'liked', title: '我喜欢的音乐', coverUrl: cover(3), songCount: 30, editable: true },
  { id: 'mine-1', title: '通勤路上', coverUrl: cover(11), songCount: 24, editable: true, description: '早上七点出门时听的' },
  { id: 'mine-2', title: '深夜循环', coverUrl: cover(16), songCount: 18, editable: true },
  ...range(5, index => ({ ...shared(index + 4), group: '收藏的歌单' })),
]
let created = 0

/** 一页 PAGE 个，一共 `total` 个 */
function pageOf<T>(make: (index: number) => T, total: number, { page }: Fields, from = 0): Fields {
  const start = (Number(page ?? 1) - 1) * PAGE
  const items = range(Math.max(0, Math.min(PAGE, total - start)), index => make(from + start + index))
  return { items, hasMore: start + PAGE < total }
}

const MAKERS: Record<string, (index: number) => Fields> = { songs: song, albums: album, artists: artist, playlists: shared }
const TOTALS: Record<string, number> = { songs: 40, albums: 20, artists: SINGERS.length, playlists: 16 }
const listOfKind = (kind: unknown, input: Fields, from = 0): Fields => {
  const id = typeof kind === 'string' && kind in MAKERS ? kind : 'songs'
  return pageOf(MAKERS[id], TOTALS[id], input, from)
}

const sections = (from: number): Fields[] => [
  { id: 'new', title: '新歌', type: 'songs', items: range(6, index => song(from + index)), more: true },
  { id: 'lists', title: '编辑挑的歌单', type: 'playlists', items: range(10, shared), more: true },
  { id: 'albums', title: '刚上架的专辑', type: 'albums', items: range(9, album), more: true },
  { id: 'artists', title: '听的人变多了', type: 'artists', items: range(SINGERS.length, artist) },
]

function explore({ tag, ...input }: Fields): unknown {
  // 选了标签时只有一个分区，整页竖着排开
  if (!tag) return sections(0)
  const { items, hasMore } = pageOf(shared, 30, input, tag === 'night' ? 3 : 7)
  return { items: [{ id: 'tagged', title: '', type: 'playlists', items }], hasMore }
}

function playlist({ id, ...input }: Fields): Fields {
  const known = mine.find(item => item.id === id)
  const count = Number(known?.songCount ?? 36)
  return { ...known, description: known?.description ?? '一份给雨天准备的歌单，按听的顺序排好了', ...pageOf(song, count, input, String(id).length) }
}

const edited = (id: unknown, change: (item: Fields) => Fields): null => {
  mine = mine.map(item => (item.id === id ? { ...item, ...change(item) } : item))
  return null
}
const resized = (sign: number) => ({ id, songs }: Fields): null =>
  edited(id, item => ({ songCount: Math.max(0, Number(item.songCount) + sign * (songs as unknown[]).length) }))

const WORDS = ['雨停以后', '林间小屋', '适合发呆', '海边', '第三个路口']

const ANSWERS: Record<string, (input: Fields) => unknown> = {
  search: ({ kind, query, ...input }) => (query === '没有' ? [] : listOfKind(kind, input, String(query).length)),
  suggest: ({ text }) => (text ? WORDS.slice(0, 3).map(word => `${String(text)} ${word}`) : WORDS),
  explore,
  exploreMore: ({ section, ...input }) => listOfKind({ new: 'songs', lists: 'playlists', albums: 'albums' }[String(section)], input),
  playlists: () => mine,
  savedAlbums: input => pageOf(album, 8, input),
  savedArtists: input => pageOf(artist, 4, input),
  playlist,
  album: input => ({ description: '录在一间朝北的屋子里，十首歌刚好一个下午', badges: [{ text: '录音室', tone: 'primary' }], ...pageOf(song, 10, input, 5) }),
  artist: () => ({
    description: '四个人的乐队，写通勤、便利店和下雨天。第一张专辑是在车库里录的。', facts: ['128 首歌', '2.4 万人关注'], followed: false,
    tabs: [{ id: 'songs' }, { id: 'albums' }, { id: 'live', title: '现场', type: 'songs' }],
  }),
  artistItems: ({ tab, ...input }) => listOfKind(tab, input, tab === 'live' ? 20 : 0),
  create: ({ title }) => {
    const id = `new-${++created}`
    mine = [mine[0], { id, title, songCount: 0, editable: true }, ...mine.slice(1)]
    return { id }
  },
  rename: ({ id, title, description }) => edited(id, () => ({ title, description })),
  delete: ({ id }) => { mine = mine.filter(item => item.id !== id); return null },
  add: resized(1),
  remove: resized(-1),
  link: ({ target }) => `https://music.example.com/share/${String((target as Fields).id)}`,
  open: ({ url }) => (/song/.test(String(url)) ? { song: song(2) } : { playlist: shared(1) }),
  similar: () => range(PAGE, index => song(index + 30)),
  lyric: () => ({ lrc: '[00:01.00]雨停以后，街灯一盏一盏亮\n[00:07.50]我把伞收进书包旁\n[00:14.00]你说慢一点也没关系' }),
}

/** 音源的搜索、歌单、专辑和播放地址 */
export function answerModSource(modId: string, method: string, input: Fields | null): unknown {
  const answer = ANSWERS[method.replace(/^source\./, '')]
  return modId === PREVIEW_SOURCE && method.startsWith('source.') && answer ? answer(input ?? {}) : undefined
}
