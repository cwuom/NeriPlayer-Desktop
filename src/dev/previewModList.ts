// 浏览器预览里装着的模组，名字和网站都是编的
import type {
  InstalledMod, ModContributions, ModIcon, ModManifest, ModPageTarget, ModPermissionId, ModSetting,
} from '@/modules/mods/types'

const DAY = 86_400_000

const iconOf = (path: string, stroke?: number): ModIcon =>
  ({ layers: [{ path, alpha: 1, x: 0, y: 0, scale: 1, rotate: 0, evenOdd: stroke === undefined, ...(stroke ? { stroke } : {}) }] })
const pageOf = (page: string, params: Record<string, unknown> = {}): ModPageTarget =>
  ({ page, params, playlist: null, album: null, artist: null, section: null })
const settingOf = (over: Pick<ModSetting, 'key' | 'type' | 'title'> & Partial<ModSetting>): ModSetting =>
  ({ description: '', options: [], min: 0, max: 1, step: 0, ...over })

const GALLERY = 'M4 5H20V19H4ZM6 7V15L10 11L14 15L16 13L18 15V7Z'
const NOTE = 'M9 17.5A3 3 0 1 1 7 14.7V5L19 3V15.500A3 3 0 1 1 17 12.700V7L9 8.300Z'
const BELL = 'M12 3A6 6 0 0 0 6 9V14L4 17H20L18 14V9A6 6 0 0 0 12 3ZM10 19A2 2 0 0 0 14 19Z'

/** 播放页上慢慢往下落的小圆点 */
const DOTS = `uniform float2 resolution;
uniform float time;
uniform float amount;
half4 main(float2 position) {
    float2 grid = position / resolution.x * 9.0;
    grid.y -= time * 0.6;
    float seed = fract(sin(dot(floor(grid), float2(12.9898, 78.233))) * 43758.5453);
    float dot = 1.0 - smoothstep(0.05, 0.09, distance(fract(grid), float2(0.5, 0.5)));
    float a = clamp(dot * step(1.0 - amount * 0.5, seed), 0.0, 1.0);
    return half4(a, a, a, a);
}`

interface Draft {
  manifest: Partial<ModManifest> & Pick<ModManifest, 'id' | 'name'>
  contributions?: Partial<ModContributions>
  over?: Partial<InstalledMod>
}

/** 没写的都用平常的样子。权限默认全部允许 */
export function previewMod({ manifest, contributions = {}, over = {} }: Draft): InstalledMod {
  const permissions = (manifest.permissions ?? []) as ModPermissionId[]
  const grants = over.grants ?? permissions
  return {
    manifest: {
      kind: 'neri', version: '1.0.0', author: 'Example', description: '', homepage: '', updateUrl: '', api: 1,
      permissions: [], networkHosts: [], settings: [], icon: '', color: '', ...manifest,
    },
    sha256: '0'.repeat(64), enabled: true, grants, serverHosts: [],
    contributions: {
      events: [], hooks: [], source: null, lxSources: {}, menu: [],
      ui: { background: null, effects: {}, texts: {}, icons: {}, theme: null, coverMotion: null, schedule: [] },
      pages: [], buttons: [], tabs: [], cards: [], home: null, ...contributions,
    },
    halt: null, haltMessage: '', haltNews: false, installedAt: Date.now() - DAY, updateNotice: null,
    accountName: null, accountAt: 0, signedInAt: 0, accountExpired: false,
    accountCard: { avatarUrl: null, detail: null, badge: null, expiresAt: null },
    synced: [], lxMode: 'fallback', quality: null, downloadQuality: null, bundled: false, activatedAt: 0,
    muted: [], files: [], sizeBytes: 18_432, homeTurn: 0, running: true, settingsRevision: 0, ...over,
    allowed: grants as ModPermissionId[],
  }
}

const gallery = previewMod({
  manifest: {
    id: 'com.example.preview', name: '画廊', version: '1.4.0', author: '示例作者', color: '#7A5AF0', icon: GALLERY,
    description: '一个什么控件都用上的模组，用来看页面、弹窗和各处放的内容', homepage: 'https://mods.example.com/gallery',
    permissions: ['ui.page', 'ui.bar', 'ui.home', 'ui.dialog', 'ui.toast', 'ui.menu', 'ui.sound', 'ui.vibrate', 'storage', 'player.read', 'library.read'],
    settings: [
      settingOf({ key: 'compact', type: 'switch', title: '紧凑排列', description: '一行多放几张图片', default: false }),
      settingOf({ key: 'notify', type: 'switch', title: '有新图片时提醒', default: false }),
      settingOf({
        key: 'style', type: 'select', title: '卡片样式', default: 'round',
        options: [{ value: 'round', title: '圆角' }, { value: 'square', title: '方角' }, { value: 'circle', title: '圆形' }],
      }),
      settingOf({
        key: 'language', type: 'select', title: '图片来自哪里', default: 'a1',
        options: Array.from({ length: 12 }, (_, index) => ({ value: `a${index + 1}`, title: `第 ${index + 1} 组` })),
      }),
      settingOf({ key: 'gap', type: 'slider', title: '间距', description: '图片之间留多宽', min: 0, max: 2, step: 0.1, default: 0.8 }),
      settingOf({ key: 'title', type: 'text', title: '页面标题', default: '我的画廊' }),
      settingOf({ key: 'reload', type: 'button', title: '重新载入', description: '按下以后日志里会多一行' }),
    ],
  },
  contributions: {
    pages: [
      { id: 'gallery', title: '画廊', icon: iconOf(GALLERY), description: '全部控件都在这一页', inset: null, hidden: false },
      { id: 'plain', title: '没有图标的一页', icon: null, description: '', inset: null, hidden: false },
      { id: 'card', title: '只给卡片用的一页', icon: null, description: '', inset: null, hidden: true },
    ],
    buttons: [
      { id: 'open', place: 'home.top', title: '画廊', icon: iconOf(GALLERY), badge: '3', page: pageOf('gallery') },
      { id: 'player', place: 'player.top', title: '画廊', icon: iconOf(BELL, 1.6), badge: null, page: pageOf('gallery') },
    ],
    tabs: [
      { id: 'gallery', place: 'library', page: pageOf('gallery'), title: '画廊', icon: iconOf(GALLERY), source: false },
      { id: 'gallery', place: 'explore', page: pageOf('gallery'), title: '画廊', icon: iconOf(GALLERY), source: false },
    ],
    cards: ['home', 'library', 'explore', 'player', 'playlist', 'album', 'artist', 'settings']
      .map(place => ({ id: `card-${place}`, place, page: pageOf('gallery', { card: place }), title: '来自画廊的卡片' })),
    menu: [{ id: 'keep', title: '放进画廊', icon: iconOf(GALLERY), sources: [], targets: ['song'] }],
    home: { page: pageOf('gallery'), order: [], hidden: [] },
  },
  over: { homeTurn: -1, muted: ['ui.sound', 'setting:notify'], files: ['manifest.json', 'main.js', 'pages/gallery.js', 'images/cover.webp'], sizeBytes: 286_720 },
})

const music = previewMod({
  manifest: {
    id: 'com.example.music', name: '示例音乐', version: '2.0.0', author: '示例作者', color: '#18A06B', icon: NOTE,
    description: '一个假的音源，有搜索、歌单、登录和自己的音质', homepage: 'https://music.example.com',
    updateUrl: 'https://music.example.com/mod.zip', networkHosts: ['music.example.com', '*.cdn.example.com'],
    permissions: ['network', 'source', 'account', 'storage', 'platform.write'],
  },
  contributions: {
    source: {
      name: '示例音乐', icon: iconOf(NOTE), qualities: ['standard', 'high', 'lossless', 'studio'],
      methods: [
        'search', 'suggest', 'url', 'lyric', 'explore', 'exploreMore', 'link', 'open', 'home', 'playlists', 'savedAlbums', 'savedArtists', 'playlist', 'album',
        'artist', 'artistItems', 'create', 'add', 'remove', 'rename', 'delete', 'like', 'liked', 'save', 'comments', 'similar', 'played',
      ],
      levels: [
        { id: 'high', title: '清晰', detail: 'MP3，每秒 320 千位', like: null },
        { id: 'studio', title: '录音室', detail: 'FLAC，24 位 / 96 kHz', like: 'hires' },
      ],
      kinds: [{ id: 'songs', title: null, type: null }, { id: 'playlists', title: null, type: null }, { id: 'albums', title: null, type: null }, { id: 'artists', title: null, type: null }],
      tags: [{ id: 'calm', title: '安静' }, { id: 'night', title: '深夜' }], linkHosts: ['music.example.com'],
      login: {
        hint: '随便填什么都能登录，密码填 wrong 会失败', form: true, qr: true, web: { url: 'https://music.example.com/login', done: [] },
        fields: [
          { key: 'server', title: '服务器', type: 'server', placeholder: 'nas.example.com:8080' },
          { key: 'name', title: '账号', type: 'text', placeholder: '' },
          { key: 'password', title: '密码', type: 'password', placeholder: '' },
        ],
      },
    },
  },
  over: {
    updateNotice: { log: '修好了歌单翻页，新增歌手页', url: 'https://music.example.com/mod.zip' },
    accountName: '小满', accountAt: Date.now(), signedInAt: Date.now() - DAY, accountExpired: true,
    accountCard: { avatarUrl: null, detail: '关注了 12 位歌手', badge: '会员', expiresAt: Date.now() + 30 * DAY },
  },
})

const dots = previewMod({
  manifest: {
    id: 'com.example.dots', name: '圆点雨', author: '示例作者', color: '#E0701E',
    description: '播放页上飘落小圆点，背景调快一点，顺便换一种主题色', permissions: ['ui.effect', 'ui.background', 'ui.theme'],
    settings: [settingOf({ key: 'amount', type: 'slider', title: '数量', min: 0.1, max: 1, step: 0.1, default: 0.5 })],
  },
  contributions: {
    ui: {
      background: { shader: null, uniforms: null, speed: 1.4, reactivity: null, saturation: 1.2, brightness: null, colors: ['#E0701E', '#7A2E8E'] },
      effects: { dots: { shader: DOTS, slot: 'player.overlay', uniforms: { amount: 0.5 }, alpha: 0.6 } },
      theme: { color: '#E0701E', followCover: false }, texts: {}, icons: {}, coverMotion: null, schedule: [],
    },
  },
  over: { enabled: false, running: false },
})

const broken = previewMod({
  manifest: {
    id: 'com.example.broken', name: '坏掉的闹钟', version: '0.3.0', author: '示例作者', icon: `stroke=1.8 ${BELL}`,
    description: '一直出错，应用已经替你关掉了', permissions: ['player.control'],
  },
  over: { halt: 'faulty', haltMessage: 'TypeError: alarm is undefined', running: false },
})

const sakura = previewMod({
  manifest: {
    id: 'neri.sakura', name: '落樱', author: 'NeriPlayer', color: '#EC6A94', description: '花瓣翻转着飘落，也可以换成枫叶色或银杏色',
    permissions: ['ui.effect'], settings: [settingOf({ key: 'amount', type: 'slider', title: '数量', min: 0.2, max: 1, step: 0.1, default: 0.6 })],
  },
  over: { bundled: true, enabled: false, running: false },
})

const lx = previewMod({
  manifest: {
    id: 'neri.lx', name: '洛雪音源', author: 'NeriPlayer', color: '#3F7BE0', icon: NOTE, networkHosts: ['*'],
    description: '导入洛雪音乐的自定义源脚本，歌放不了时由它们提供播放地址', permissions: ['network', 'source'],
  },
  over: { bundled: true },
})

const script = previewMod({
  manifest: {
    id: 'lx.example-script', kind: 'lx', name: '示例脚本', version: 'v3', author: '示例作者', networkHosts: ['*'], permissions: ['network', 'source'],
  },
  contributions: { lxSources: { wy: { name: '示例', qualities: ['128k', '320k', 'flac'] } } },
})

export const previewModList = (): InstalledMod[] => [gallery, music, dots, broken, lx, script, sakura]

/** 从文件或者粘贴的脚本安装时拿到的那一个 */
export const clockMod = (): InstalledMod => previewMod({
  manifest: {
    id: 'com.example.clock', name: '桌面时钟', version: '1.2.0', author: '示例作者', color: '#2F6FDE', homepage: 'https://clock.example.com',
    description: '在首页放一个时钟，也能让歌到点停下', networkHosts: ['*'],
    permissions: ['ui.page', 'ui.bar', 'network', 'player.control', 'history.read', 'device.state', 'ui.vibrate'],
    settings: [settingOf({ key: 'seconds', type: 'switch', title: '显示秒', default: true })],
  },
  over: { files: ['manifest.json', 'main.js', 'face.webp'], sizeBytes: 42_300 },
})
