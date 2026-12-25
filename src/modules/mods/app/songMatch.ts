// 两首歌像不像，和手机端导入歌单、对照平台歌曲用的是同一套打分
export interface MatchCandidate {
  title: string
  artist: string
  album: string
  durationMs: number
}

interface Reading { title: string, artist: string }

const SURE = 70
const MIN_SCORE = 45
/** 版本对不上、歌手对不上时最多给这么多，够不着「有把握」 */
const UNSURE_CEILING = 69
const TITLE_WEIGHT = 62
const ARTIST_WEIGHT = 38
const TITLE_ONLY_CEILING = 80
const FREE_TEXT_FULL_SCORE = 96
const PRIMARY_READING_BONUS = 2
const VERSION_MISMATCH_TITLE_SIMILARITY = 0.45
const MIN_CONTAINMENT_RATIO = 0.6

const BRACKETS = /[(（[【][^)）\]】]*[)）\]】]/g
const DASH_SUFFIX = /\s+[-–—]\s+.*$/
const FEATURING_TAIL = /\s+(?:feat\.?|ft\.?|featuring)\s.*$/i
const ARTIST_SEPARATOR = /[/、,，;；&+|]|\s+(?:feat\.?|ft\.?|featuring|with|vs\.?|x|×)\s+/i
const TITLE_SEPARATOR = /\s+[-–—−~]+\s+|\s*——\s*|\s+[|｜]\s+|\s*｜\s*|\s+·\s+/

/** 一边有一边没有，就不是同一个版本。同一行里的写法算一类 */
const VERSION_MARKERS = [
  ['live', '现场', '演唱会', 'concert', '音乐节'],
  ['remix', 'mix', 'dj', '混音', 'bootleg', 'mashup'],
  ['伴奏', 'instrumental', 'inst', 'karaoke', 'off vocal', '纯音乐', 'ktv'],
  ['翻唱', 'cover', '翻自', '原唱'],
  ['acoustic', '不插电', 'unplugged'],
  ['demo', '试听'],
  ['sped up', 'speed up', 'nightcore', '加速', 'slowed', '降调', '升调', '变调', 'reverb'],
  ['女声', '男声', '童声', '女版', '男版', '戏腔', '烟嗓'],
  ['piano', '钢琴', '吉他', 'guitar', '八音盒', '交响', 'orchestra'],
  ['铃声', '片段', 'cut', 'tv size', 'short ver'],
]
/** 这些「版」和原曲是同一份录音 */
const NEUTRAL_EDITIONS = [
  '完整版', '原版', '正式版', '专辑版', '录音室版', '单曲版', '重制版', '新版', '标准版', '豪华版',
  '纪念版', '精选版', '高清版', '无损版', '电影版', '电视剧版', '剧场版', '动画版', '游戏版', '原声版',
]

/** 歌名里常见的繁体字，合并以后两岸平台的写法才对得上 */
const TRADITIONAL = '愛個們來時會過這開關讓說話聲歲誰夢淚戀獨單雙飛風雲電燈場紅綠藍遠還邊難離傷憶記終給緣陽陰龍鳳馬鳥魚聽見觀覺樂無為與從後頭顏臉語請謝讀寫書畫車輪運動靜國際東華麗現實間問題總結約純練習舊萬億師團轉變歡樣機會極橋權歸殘滿滅燒爾戰爭鐘錢銀鐵錯長門閃陳陸隨險雖雜霧靈響頁順預領頻願類顯驚體鬥魯鮮黃點齊'
const SIMPLIFIED = '爱个们来时会过这开关让说话声岁谁梦泪恋独单双飞风云电灯场红绿蓝远还边难离伤忆记终给缘阳阴龙凤马鸟鱼听见观觉乐无为与从后头颜脸语请谢读写书画车轮运动静国际东华丽现实间问题总结约纯练习旧万亿师团转变欢样机会极桥权归残满灭烧尔战争钟钱银铁错长门闪陈陆随险虽杂雾灵响页顺预领频愿类显惊体斗鲁鲜黄点齐'
const SIMPLER = new Map([...TRADITIONAL].map((from, index) => [from, [...SIMPLIFIED][index]]))

/** 简繁、全半角合并，去标点，小写 */
export function normalizeTitle(value: string): string {
  const plain = [...value.normalize('NFKC').toLowerCase()].map(letter => SIMPLER.get(letter) ?? letter).join('')
  return plain.replace(/[^\p{L}\p{N}]+/gu, ' ').trim()
}

const compact = (value: string): string => value.replace(/ /g, '')
const compactTitle = (value: string): string => compact(normalizeTitle(value))

/** 去掉括号、「 - xxx 版」尾巴和 feat 后缀，只留歌名主体 */
export function titleCore(value: string): string {
  const stripped = value.replace(BRACKETS, ' ').replace(DASH_SUFFIX, ' ').replace(FEATURING_TAIL, ' ')
  return normalizeTitle(stripped) || normalizeTitle(value)
}

/** 英文标记要整词匹配，否则 mix 会命中 mixtape。`text` 是归一过的，词和词之间只有一个空格 */
const hasMarker = (text: string, marker: string): boolean =>
  /^[a-z ]+$/.test(marker) ? hasWord(text, marker) : text.includes(marker)

function hasWord(text: string, word: string): boolean {
  for (let at = text.indexOf(word); at >= 0; at = text.indexOf(word, at + 1)) {
    if (!/[a-z0-9]/.test(text[at - 1] ?? ' ') && !/[a-z0-9]/.test(text[at + word.length] ?? ' ')) return true
  }
  return false
}

/** 「抖音版」「治愈版」之类上面没列到的统一算一类，免得把改编版当成原曲 */
function hasVariantEdition(value: string): boolean {
  const notes = [...(value.match(BRACKETS) ?? []), ...(DASH_SUFFIX.exec(value) ?? [])].map(compactTitle)
  return notes.some(note => note.endsWith('版') && !NEUTRAL_EDITIONS.some(edition => note.endsWith(edition)))
}

function versionsOf(value: string): number[] {
  const text = normalizeTitle(value)
  const found = VERSION_MARKERS.flatMap((group, index) => (group.some(marker => hasMarker(text, marker)) ? [index] : []))
  return found.length || !hasVariantEdition(value) ? found : [VERSION_MARKERS.length]
}

/** 歌手那一栏只看括号里的说明，「DJ Snake」不是点名要 DJ 版 */
const wantedVersions = ({ title, artist }: Reading): string =>
  versionKey([...versionsOf(title), ...versionsOf((artist.match(BRACKETS) ?? []).join(' '))])
const versionKey = (versions: number[]): string => [...new Set(versions)].sort((a, b) => a - b).join()

export const splitArtists = (value: string): string[] =>
  [...new Set(value.replace(BRACKETS, ' ').split(ARTIST_SEPARATOR).map(normalizeTitle).filter(Boolean))]

function grams(text: string): Map<string, number> {
  const counts = new Map<string, number>()
  for (let index = 0; index + 2 <= text.length; index++) {
    const gram = text.slice(index, index + 2)
    counts.set(gram, (counts.get(gram) ?? 0) + 1)
  }
  return counts
}

/** 按二元组重合度算相似度，对错别字和多一两个字比较宽容 */
function bigramSimilarity(left: string, right: string): number {
  if (left === right) return left ? 1 : 0
  if (left.length < 2 || right.length < 2) return 0
  const others = grams(right)
  const shared = [...grams(left)].reduce((sum, [gram, count]) => sum + Math.min(count, others.get(gram) ?? 0), 0)
  return (2 * shared) / (left.length + right.length - 2)
}

function coreSimilarity(expected: string, candidate: string): number {
  const [shorter, longer] = [expected, candidate].sort((a, b) => a.length - b.length)
  const ratio = shorter.length / longer.length
  const contained = shorter.length >= 2 && ratio >= MIN_CONTAINMENT_RATIO && longer.includes(shorter)
  return contained ? 0.5 + 0.35 * ratio : bigramSimilarity(expected, candidate) * 0.8
}

function titleSimilarity(expected: string, candidate: string, wanted: string): number {
  const full = [compactTitle(expected), compactTitle(candidate)]
  if (!full[0] || !full[1]) return 0
  if (full[0] === full[1]) return 1
  const sameVersion = wanted === versionKey(versionsOf(candidate))
  const core = [compact(titleCore(expected)), compact(titleCore(candidate))]
  if (core[0] === core[1]) return sameVersion ? 0.97 : VERSION_MISMATCH_TITLE_SIMILARITY
  return coreSimilarity(core[0], core[1]) * (sameVersion ? 1 : 0.8)
}

/** 「周杰伦」与「周杰伦 Jay Chou」算同一个人 */
function sameArtist(left: string, right: string): boolean {
  const [shorter, longer] = [compact(left), compact(right)].sort((a, b) => a.length - b.length)
  if (shorter === longer) return true
  if (shorter.length >= 2 && longer.includes(shorter)) return true
  return shorter.length >= 4 && bigramSimilarity(shorter, longer) >= 0.8
}

function artistSimilarity(expected: string, candidate: string): number {
  const wanted = splitArtists(expected)
  const given = splitArtists(candidate)
  if (!wanted.length) return 0
  if (!given.length) return 0.3
  const matched = wanted.filter(artist => given.some(other => sameArtist(artist, other)))
  if (matched.length === wanted.length) return 1
  if (!matched.length) return 0
  return matched[0] === wanted[0] ? 0.9 : 0.75
}

/** 没写歌手的一行可能是「歌名 歌手」连写，按候选的歌名拆开再比歌手 */
function titleOnlyScore(text: string, candidate: MatchCandidate): number {
  const versions = versionKey(versionsOf(text))
  const score = TITLE_ONLY_CEILING * titleSimilarity(text, candidate.title, versions)
  const query = compactTitle(text)
  const title = compact(titleCore(candidate.title))
  const comparable = title.length >= 2 && query.length > title.length && query.includes(title)
  if (!comparable || versions !== versionKey(versionsOf(candidate.title))) return score
  const rest = query.replace(title, '')
  const artists = splitArtists(candidate.artist).map(compact).filter(artist => artist.length >= 2)
  const explained = artists.some(artist => rest.includes(artist) || (rest.length >= 2 && artist.includes(rest)))
  return explained ? Math.max(score, FREE_TEXT_FULL_SCORE) : score
}

function readingScore(reading: Reading, candidate: MatchCandidate): number {
  if (!reading.artist.trim()) return titleOnlyScore(reading.title, candidate)
  return TITLE_WEIGHT * titleSimilarity(reading.title, candidate.title, wantedVersions(reading))
    + ARTIST_WEIGHT * artistSimilarity(reading.artist, candidate.artist)
}

/** 写明了歌手，候选里却一个都对不上。歌名、时长再像也不能直接采用 */
function lacksArtist(reading: Reading, candidate: MatchCandidate): boolean {
  const given = splitArtists(candidate.artist)
  const wanted = splitArtists(reading.artist)
  return wanted.length > 0 && !wanted.some(artist => given.some(other => sameArtist(artist, other)))
}

const DURATION_STEPS: [number, number][] = [[3_000, 4], [8_000, 2], [15_000, 0], [30_000, -6]]

function durationBonus(expected: number, actual: number): number {
  if (expected <= 0 || actual <= 0) return 0
  const delta = Math.abs(expected - actual)
  return DURATION_STEPS.find(([within]) => delta <= within)?.[1] ?? -14
}

function albumBonus(expected: string, actual: string): number {
  const album = normalizeTitle(expected)
  return album && album === normalizeTitle(actual) ? 3 : 0
}

/** 视频的标题常写成「歌手 - 歌名」，作者又是搬运的人，拆开的两种读法也一起试 */
function readingsOf({ title, artist }: MatchCandidate): Reading[] {
  const parts = title.split(TITLE_SEPARATOR).map(part => part.trim()).filter(Boolean)
  const others = parts.length === 2 ? [{ title: parts[0], artist: parts[1] }, { title: parts[1], artist: parts[0] }] : []
  return [{ title, artist }, ...others]
}

export function matchScore(wanted: MatchCandidate, candidate: MatchCandidate): number {
  const bonus = durationBonus(wanted.durationMs, candidate.durationMs) + albumBonus(wanted.album, candidate.album)
  const scores = readingsOf(wanted).map((reading, index) => {
    const mismatched = wantedVersions(reading) !== versionKey(versionsOf(candidate.title)) || lacksArtist(reading, candidate)
    const score = readingScore(reading, candidate) + (index === 0 ? PRIMARY_READING_BONUS : 0) + bonus
    return Math.min(Math.max(0, Math.round(score)), mismatched ? UNSURE_CEILING : 100)
  })
  return Math.max(...scores)
}

export interface Closest { index: number, score: number, sure: boolean }

/** 候选里最像的那一首，都不像时是 null。一样像时选前面的 */
export function closestSong(wanted: MatchCandidate, candidates: readonly MatchCandidate[]): Closest | null {
  let best: Closest | null = null
  candidates.forEach((candidate, index) => {
    const score = matchScore(wanted, candidate)
    if (score >= MIN_SCORE && (!best || score > best.score)) best = { index, score, sure: score >= SURE }
  })
  return best
}

/** 去掉括号和多余的歌手再搜一次用的词，和原来一样时是 null */
export function fallbackQuery(wanted: MatchCandidate, query: string): string | null {
  const plain = [titleCore(wanted.title), splitArtists(wanted.artist)[0] ?? ''].filter(Boolean).join(' ')
  return plain && normalizeTitle(plain) !== normalizeTitle(query) ? plain : null
}

/** 先按歌名和歌手搜，没有把握时换个简单的词再搜一次 */
export async function bestMatch<T extends MatchCandidate>(
  wanted: MatchCandidate, search: (query: string) => Promise<readonly T[]>,
): Promise<{ song: T, score: number, sure: boolean } | null> {
  const query = [wanted.title, wanted.artist].map(part => part.trim()).filter(Boolean).join(' ')
  const first = await search(query)
  const found = closestSong(wanted, first)
  const again = found?.sure ? null : fallbackQuery(wanted, query)
  const songs = again ? [...first, ...await search(again)] : first
  const best = again ? closestSong(wanted, songs) : found
  return best && { song: songs[best.index], score: best.score, sure: best.sure }
}
