// 浏览器预览里模组页面的内容：一页摆着全部内容块，几个按钮会弹出各种窗口。
// 内容照着 共用仓库的 mod/examples/block-gallery.js 写，函数换成编号。歌名、人名都是编的
import { emit } from '@tauri-apps/api/event'
import glyphs from '@neri-core/mod/assets/mod/glyphs.json'
import { sampleCover } from './previewCovers'

type Fields = Record<string, unknown>

/** 示例模组和它的那一页，previewModList.ts 里登记的是同一个 */
const PREVIEW_MOD = 'com.example.preview'
export const PREVIEW_PAGE = 'gallery'
/** 歌曲的封面要写在联网名单里才显示 */
export const PREVIEW_PICTURE_HOST = 'pictures.example.com'

/** 弹窗里的内容块是临时的一页 */
const DIALOG_PAGE = 'dialog'
const PICTURE = 'images/cover.webp'
const TITLES = ['雨停以后', '七点的电车', '绿色台灯', '慢一点的夏天', '海边便利店', '第三个路口', '纸飞机备忘录', '晚安频率']
const SINGERS = ['林间小屋', '周末乐队', 'North Pier', '白桥']

const run = (number: number): Fields => ({ '@': number })
const [NOTHING, MORE, LIST, FORM, BLOCKS, PROGRESS, SNACKBAR, CONSENT, WEB, BACK] = Array.from({ length: 10 }, (_, index) => index + 1)

const heading = (text: string, detail = '', over: Fields = {}): Fields => ({ type: 'heading', text, detail, ...over })
const songs = (from: number, count: number) => Array.from({ length: count }, (_, at) => ({
  source: 'netease', id: String(900_000 + from + at), title: TITLES[(from + at) % TITLES.length], artist: SINGERS[(from + at) % SINGERS.length],
  album: `第 ${at % 3 + 1} 张`, durationMs: 171_000 + at * 9_000, coverUrl: `https://${PREVIEW_PICTURE_HOST}/${from + at}.jpg`,
}))
const covers = (count: number, over: (index: number) => Fields = () => ({})) => Array.from({ length: count }, (_, index) => ({
  title: `${TITLES[index % TITLES.length]}精选`, detail: SINGERS[index % SINGERS.length], coverUrl: PICTURE, onClick: run(NOTHING), ...over(index),
}))

const hero = (): Fields => ({
  type: 'hero', title: '内容块样本', detail: '照着改就能用', coverUrl: PICTURE, facts: ['自由排版', '图表', '图文混排'],
  description: '这一页只用了页面权限，不联网，也不读取任何数据。每一段写法都在脚本里，复制出来改几个字就是自己的。',
  buttons: [{ title: '列表', style: 'primary', icon: 'Info', onClick: run(LIST) }, { title: '填一张表', onClick: run(FORM) }, { title: '内容块', style: 'outline', onClick: run(BLOCKS) }],
})

const words = (): Fields[] => [
  { type: 'text', markdown: true, selectable: true, text: '## 用 Markdown 写\n一段普通的话，里面有**粗体**、*斜体*、~~划掉的字~~和 `代码`。\n\n- 列表\n- 也可以[打开自己的一页](page:gallery)\n- 或者[一个网站](https://example.com/guide)\n\n> 引用别人说的话' },
  { type: 'text', spans: [{ text: '今天听了 ' }, { text: '3 小时', bold: true, size: 24, color: 'primary' }, { text: '，比昨天多。' }] },
  { type: 'note', title: '写给你', text: '四种语气各有一种颜色', button: { title: '知道了', onClick: run(NOTHING) } },
  { type: 'note', tone: 'success', text: '已经存好了' },
  { type: 'note', tone: 'warning', text: '还差一步' },
  { type: 'note', tone: 'error', text: '没有取到内容' },
  { type: 'image', url: PICTURE, ratio: 3, caption: '图片可以写比例和说明' },
  { type: 'buttons', items: [
    { title: '进度', style: 'primary', onClick: run(PROGRESS) }, { title: '提示条', onClick: run(SNACKBAR) }, { title: '要一项权限', style: 'outline', onClick: run(CONSENT) },
    { title: '打开网页', style: 'text', onClick: run(WEB) }, { title: '删掉', style: 'danger', onClick: run(NOTHING) }, { title: '点不了', enabled: false, onClick: run(NOTHING) },
  ] },
  { type: 'divider' },
  { type: 'empty', title: '这里还没有东西', detail: '收藏几首歌以后再来看', icon: 'Album', button: { title: '去找歌', onClick: run(NOTHING) } },
]

const controls = (): Fields[] => [
  { type: 'search', id: 'find', placeholder: '搜索这一页', onSubmit: run(NOTHING) },
  { type: 'chips', id: 'mood', multiple: true, value: ['slow'], options: [{ value: 'slow', title: '慢歌', icon: 'Nightlife' }, { value: 'fast', title: '快歌', icon: 'Bolt' }, { value: 'live', title: '现场', icon: 'Mic' }] },
  { type: 'tabs', id: 'when', value: 'week', options: [{ value: 'day', title: '今天' }, { value: 'week', title: '本周' }, { value: 'year', title: '今年' }] },
  heading('连成一张卡片的控件'),
  { type: 'switch', id: 'auto', title: '自动换一批', detail: '每天早上换', value: true },
  { type: 'select', id: 'order', title: '排序', value: 'new', options: [{ value: 'new', title: '最新的在前' }, { value: 'old', title: '最早的在前' }] },
  { type: 'slider', id: 'count', title: '一次几首', min: 5, max: 50, step: 5, value: 20, unit: ' 首' },
  { type: 'input', id: 'name', title: '名字', placeholder: '给它起个名字' },
  { type: 'input', id: 'secret', kind: 'password', title: '口令' },
  { type: 'input', id: 'words', kind: 'multiline', title: '备注', value: '可以写好几行\n第二行' },
]

const lists = (): Fields[] => [
  { type: 'list', id: 'rows', items: [
    { title: '能打开的一行', detail: '后面有一个箭头', icon: 'MusicNote', open: { page: PREVIEW_PAGE, params: { about: true } } },
    { title: '带图片和按钮', detail: '右边是两个小按钮', coverUrl: PICTURE, onClick: run(NOTHING), buttons: [{ title: '播放', icon: 'PlayCircle', onClick: run(NOTHING) }, { title: '收藏', icon: 'Favorite', onClick: run(NOTHING) }] },
    { title: '带菜单', value: '12 首', menu: [{ title: '排到最前面', onClick: run(NOTHING) }], swipe: { end: { title: '移除', style: 'danger', onClick: run(NOTHING) } } },
    { title: '清空', danger: true, onClick: run(NOTHING) }, { title: '现在点不了', enabled: false, onClick: run(NOTHING) },
  ] },
  heading('横着的一排', '', { open: { page: PREVIEW_PAGE, params: { about: true } } }),
  { type: 'covers', items: covers(10, index => (index ? {} : { badge: '新', overlay: { title: '播放', icon: 'PlayCircle', onClick: run(NOTHING) } })) },
  { type: 'covers', shape: 'round', items: covers(9, index => ({ title: SINGERS[index % 4], detail: '' })) },
  heading('网格'),
  { type: 'covers', grid: true, shape: 'wide', items: covers(5) },
  heading('一首一首的歌'),
  { type: 'songs', paged: true, items: songs(20, 12) },
  { type: 'songs', id: 'songs', items: songs(0, 6), more: run(MORE) },
]

const charts = (): Fields[] => [
  { type: 'stats', items: [
    { title: '听了', value: '6 小时', detail: '比上周多 40 分钟', icon: 'Headphones' }, { title: '歌曲', value: '128' }, { title: '歌手', value: '37' }, { title: '最晚', value: '01:24' },
  ] },
  heading('这一周', '两条线放在一起比'),
  { type: 'chart', kind: 'area', unit: ' 分钟', labels: ['一', '二', '三', '四', '五', '六', '日'], series: [
    { title: '本周', values: [32, 48, 20, 65, 40, 96, 72] }, { title: '上周', values: [28, 30, 44, 35, 52, 60, 58] },
  ] },
  heading('都听了什么'),
  { type: 'chart', kind: 'donut', center: '6 小时', unit: '%', items: [{ title: '流行', value: 46 }, { title: '摇滚', value: 27 }, { title: '电子', value: 18 }, { title: '古典', value: 9 }] },
  { type: 'bars', items: [{ title: '林间小屋', value: 42, label: '42 次' }, { title: 'North Pier', value: 30, label: '30 次' }, { title: '白桥', value: 11, label: '11 次' }] },
  { type: 'progress', title: '这个月的目标', detail: '还差 4 小时', value: 0.68 }, { type: 'progress', title: '正在整理' },
]

const tile = ([icon, title, detail]: string[]): Fields => ({ type: 'view', style: { padding: 16, gap: 6, corner: 20, color: 'surfaceContainerHigh' }, items: [
  { type: 'icon', icon, color: 'primary' }, { type: 'text', text: title, style: 'title' }, { type: 'text', text: detail, style: 'caption' },
] })

const layouts = (): Fields[] => [
  { type: 'view', title: '一张能点的卡片', layout: 'row', animate: true, onClick: run(NOTHING), style: { padding: 16, gap: 14, align: 'center', corner: 24, color: 'surfaceContainer' }, items: [
    { type: 'view', layout: 'stack', style: { width: 44, height: 44, align: 'center', justify: 'center', corner: 'full', color: 'primary/0.16' }, items: [{ type: 'icon', icon: 'Star', color: 'primary' }] },
    { type: 'view', style: { weight: 1, gap: 2 }, items: [{ type: 'text', text: '一张能点的卡片', style: 'title', lines: 1 }, { type: 'text', text: '左边图标，中间两行字', style: 'caption' }] },
  ] },
  { type: 'view', layout: 'stack', bleed: true, style: { height: 168, justify: 'end', padding: 24, gradient: { colors: ['primary', 'tertiary'], angle: 25 } }, items: [
    { type: 'view', layout: 'row', style: { width: 'fill', justify: 'end' }, items: [{ type: 'icon', icon: 'Album', size: 132, color: 'onPrimary/0.22', style: { rotate: -14, offset: [18, 20] } }] },
    { type: 'text', text: '一直画到屏幕两边', size: 26, weight: 700, color: 'onPrimary' },
  ] },
  { type: 'view', layout: 'row', scroll: true, bleed: true, style: { gap: 12, padding: [0, 16] }, items: ['Piano', 'Mic', 'Speaker', 'Radio', 'Podcasts', 'Lyrics', 'Album', 'Star'].map(icon => ({
    type: 'view', layout: 'stack', style: { width: 132, height: 132, corner: 24, align: 'center', justify: 'center', color: 'secondaryContainer' },
    items: [{ type: 'icon', icon, size: 96, color: 'primary/0.5', style: { blur: 18 } }, { type: 'icon', icon, size: 36 }],
  })) },
  { type: 'view', layout: 'flow', style: { gap: 8 }, items: ['华语', '日语', '纯音乐', '现场', '翻唱', '电影原声', '睡前'].map(text => ({
    type: 'view', style: { padding: [6, 14], corner: 'full', border: { width: 1, color: 'outlineVariant' } }, items: [text],
  })) },
  { type: 'grid', minWidth: 150, items: [['Headphones', '耳机', '接上就继续'], ['Nightlife', '睡前', '半小时后停下'], ['Mood', '心情', '听起来轻快'], ['Bolt', '运动', '每分钟 150 拍']].map(tile) },
]

const gallery = (): Fields => ({
  title: '画廊', actions: [{ title: '分享', icon: 'Share', onClick: run(NOTHING) }, { title: '返回', onClick: run(BACK) }],
  blocks: [hero(), { type: 'pager', id: 'parts', sticky: true, pages: [
    { id: 'list', title: '列表', blocks: lists() }, { id: 'control', title: '控件', blocks: controls() }, { id: 'chart', title: '图表', blocks: charts() },
    { id: 'layout', title: '排版', blocks: layouts() }, { id: 'text', title: '文字', blocks: words() },
  ] }],
})

const card = (): Fields => ({ blocks: [{ type: 'covers', items: covers(8) }, { type: 'progress', title: '今天的目标', value: 0.4 }] })
const about = (): Fields => ({ title: '关于这一页', blocks: [
  { type: 'text', style: 'title', text: '脚本里只有内容' }, { type: 'text', text: '没有写任何动画、边距和深色模式的代码。' }, { type: 'button', title: '返回', style: 'tonal', onClick: run(BACK) },
] })
const inDialog = (): Fields => ({ blocks: [
  { type: 'image', url: PICTURE, ratio: 2.4 }, { type: 'switch', id: 'keep', title: '以后都这样', value: true },
  { type: 'slider', id: 'level', title: '多大声', min: 0, max: 100, step: 1, value: 60, unit: '%' },
] })

function contentOf(page: unknown, params: Fields): Fields {
  if (page === DIALOG_PAGE) return inDialog()
  if (params.card) return card()
  return params.about ? about() : gallery()
}

/** 页面里的图标由脚本库换成路径，这里照样换一次 */
const outlines = new Map(glyphs.map(({ key, outline }) => [key, { layers: [{ path: outline }] }]))
function drawIcons(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(drawIcons)
  if (!value || typeof value !== 'object') return value
  return Object.fromEntries(Object.entries(value).map(([key, inside]) =>
    [key, key === 'icon' && typeof inside === 'string' ? outlines.get(inside) : drawIcons(inside)]))
}

let revision = 0
let request = 1_000_000

/** 装作脚本调用了应用的一个功能 */
function ask(operation: string, input: Fields): void {
  void emit('mod-request', { id: ++request, modId: PREVIEW_MOD, modName: '画廊', operation, input: JSON.stringify(input) })
}

const PRESSED: Record<number, (view: unknown) => void> = {
  [LIST]: () => ask('ui.dialog', { title: '放到哪一组', message: '点一项就算选好了', icon: 'mod', items: [
    { type: 'heading', title: '最近用过' }, { title: '通勤路上', detail: '24 首', icon: 'MusicNote' }, { title: '深夜循环', detail: '61 首', icon: 'Nightlife' },
    { type: 'heading', title: '其他' }, ...TITLES.map(title => ({ title: `${title}合集` })), { title: '新建一组', icon: 'Star' },
  ] }),
  [FORM]: () => ask('ui.dialog', { title: '新建一组', sheet: true, confirm: '建好', fields: [
    { type: 'text', key: 'name', title: '名字', default: '周末' }, { type: 'switch', key: 'pin', title: '放在最前面', default: true },
    { type: 'choice', key: 'moods', title: '想听什么', multiple: true, min: 1, max: 3, default: ['慢歌'], options: ['慢歌', '快歌', '现场', '纯音乐'].map(title => ({ title })) },
  ] }),
  [BLOCKS]: () => ask('ui.dialog', { title: '试听设置', icon: 'Headphones', page: { page: DIALOG_PAGE }, buttons: [{ title: '保存' }, { title: '清掉', tone: 'danger' }] }),
  [PROGRESS]: () => ask('ui.progress', { handle: 'preview', title: '正在整理歌单', icon: 'mod', message: '第 34 首，共 80 首', value: 0.42 }),
  [SNACKBAR]: () => ask('ui.snackbar', { text: '已经从这一组里拿掉「雨停以后」', icon: 'Delete', action: '撤销', duration: 'long' }),
  [CONSENT]: () => ask('app.consent', { permission: 'library.read', setting: null, reason: '用来算出你最近常听的歌手', canMute: true }),
  [WEB]: () => ask('ui.open', { url: 'https://example.com/guide?from=gallery' }),
  [BACK]: view => ask('page.back', { view }),
}

function pressed({ run: number, view }: Fields): null {
  PRESSED[Number(number)]?.(view)
  return null
}

/** 预览里没有应用自己的图片协议，换成样例封面。地址里有数字的每次都是同一张 */
let drawn = 0
function replacePicture(event: Event): void {
  const image = event.target
  if (!(image instanceof HTMLImageElement) || !/^(neri-|https?:\/\/(neri-|pictures\.example))/.test(image.src)) return
  event.stopImmediatePropagation()
  image.src = sampleCover(Number(/(\d+)\.jpg/.exec(decodeURIComponent(image.src))?.[1] ?? drawn++))
}
if (typeof document !== 'undefined') document.addEventListener('error', replacePicture, true)

const ANSWERS: Record<string, (input: Fields) => unknown> = {
  'page.load': input => ({ revision: ++revision, ...drawIcons(contentOf(input.page, (input.params ?? {}) as Fields)) as Fields }),
  'page.run': pressed,
  'page.more': ({ page }) => ({ items: songs(Number(page) * 6, 6), hasMore: Number(page) < 4 }),
}

/** 页面、弹窗里要问模组的 */
export function answerModPage(modId: string, method: string, input: Fields | null): unknown {
  return modId === PREVIEW_MOD ? ANSWERS[method]?.(input ?? {}) : undefined
}
