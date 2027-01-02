// 后端交来的模组资料，字段名和手机端存盘的一样。脚本声明的内容不可信：文字只当普通文字显示

export type ModPermissionId =
  | 'network' | 'network.lan' | 'storage' | 'source' | 'account'
  | 'player.read' | 'audio.read' | 'player.control' | 'playback.modify' | 'audio.effects'
  | 'lyrics.modify' | 'search.modify' | 'lists.modify' | 'metadata.modify' | 'downloads'
  | 'library.read' | 'library.write' | 'platform.read' | 'platform.write'
  | 'server' | 'server.lan'
  | 'ui.menu' | 'ui.toast' | 'ui.dialog' | 'ui.share' | 'ui.background' | 'ui.effect' | 'ui.icon'
  | 'ui.theme' | 'ui.text' | 'history.read' | 'downloads.read' | 'downloads.write'
  | 'ui.vibrate' | 'ui.sound' | 'player.volume' | 'device.state' | 'history.modify'
  | 'ui.gesture' | 'ui.page' | 'ui.bar' | 'ui.home'

/** 24×24 画布上的一层。`color` 省略时跟随所在位置的颜色，`stroke` 是线宽，省略时填充 */
export interface ModIconLayer {
  path: string
  color?: string
  stroke?: number
  alpha: number
  x: number
  y: number
  scale: number
  rotate: number
  evenOdd: boolean
}

export interface ModIcon {
  layers: ModIconLayer[]
  selected?: ModIconLayer[]
}

export interface ModSettingOption { value: string, title?: string }

export interface ModSetting {
  key: string
  type: 'switch' | 'select' | 'slider' | 'text' | 'button'
  title: string
  description: string
  default?: ModSettingValue
  options: ModSettingOption[]
  min: number
  max: number
  step: number
}

export type ModSettingValue = string | number | boolean
export type ModSettings = Record<string, ModSettingValue>

export interface ModManifest {
  id: string
  kind: 'neri' | 'lx'
  name: string
  version: string
  author: string
  description: string
  homepage: string
  updateUrl: string
  api: number
  permissions: string[]
  networkHosts: string[]
  settings: ModSetting[]
  icon: string
  color: string
}

/** 歌单、专辑和歌手不为空时打开的是自己音源里的那一个 */
export interface ModPageTarget {
  page: string
  params: Record<string, unknown>
  playlist: Record<string, unknown> | null
  album: Record<string, unknown> | null
  artist: Record<string, unknown> | null
  section: Record<string, unknown> | null
}

export interface ModPageSpec {
  id: string
  title: string
  icon: ModIcon | null
  description: string
  inset: number | null
  /** 只给卡片、标签或别的页面用，不列在模组详情里。照样能打开 */
  hidden: boolean
}

export interface ModBarButton {
  id: string
  place: string
  title: string
  icon: ModIcon | null
  /** 空文字只显示一个小圆点 */
  badge: string | null
  page: ModPageTarget | null
}

export interface ModPageTab {
  id: string
  place: string
  page: ModPageTarget
  title: string | null
  icon: ModIcon | null
  source: boolean
}

export interface ModCard { id: string, place: string, page: ModPageTarget, title: string | null }
export interface ModHomeSpec { page: ModPageTarget | null, order: string[], hidden: string[] }

export interface ModQualityLevel { id: string, title: string, detail: string | null, like: string | null }
export interface ModListKind { id: string, title: string | null, type: string | null }
export interface ModSourceTag { id: string, title: string }
export interface ModLoginField { key: string, title: string, type: string, placeholder: string }
export interface ModWebLogin { url: string, done: string[] }

export interface ModLoginSpec {
  hint: string
  fields: ModLoginField[]
  form: boolean
  qr: boolean
  web: ModWebLogin | null
}

export interface ModSourceSpec {
  name: string
  qualities: string[]
  methods: string[]
  login: ModLoginSpec | null
  icon: ModIcon | null
  levels: ModQualityLevel[]
  kinds: ModListKind[]
  tags: ModSourceTag[]
  linkHosts: string[]
}

export interface LxSourceSpec { name: string, qualities: string[] }

/** `sources` 为空时每首歌的菜单里都有 */
export interface ModMenuItem { id: string, title: string, icon: ModIcon | null, sources: string[], targets: string[] }

export interface ModTheme { color: string, followCover: boolean }

export interface ModCoverPose {
  at: number, x: number, y: number, scale: number, rotate: number, rotateX: number, rotateY: number
  alpha: number, pivotX: number, pivotY: number
}

export interface ModCoverMotion {
  style: string | null
  always: boolean
  stiffness: number | null
  damping: number | null
  top: string | null
  poses: ModCoverPose[]
}

/** 省略的字段保持应用默认值。`shader` 为空时只调整内置背景的参数 */
export interface ModBackground {
  shader: string | null
  uniforms: Record<string, unknown> | null
  speed: number | null
  reactivity: number | null
  saturation: number | null
  brightness: number | null
  colors: string[] | null
}

export interface ModEffect { shader: string, slot: string, uniforms: Record<string, unknown> | null, alpha: number }

export interface ModLook {
  background: ModBackground | null
  effects: Record<string, ModEffect>
  texts: Record<string, Record<string, string>>
  icons: Record<string, ModIcon>
  theme: ModTheme | null
  coverMotion: ModCoverMotion | null
}

/** 起止两天都包含在内。`MM-dd` 每年重复，可以跨年；`yyyy-MM-dd` 只算那一年 */
export interface ModDateRange { from: string, to: string | null }
export interface ModScheduledLook extends ModLook { dates: ModDateRange[] }
export interface ModUi extends ModLook { schedule: ModScheduledLook[] }

export interface ModContributions {
  events: string[]
  hooks: string[]
  source: ModSourceSpec | null
  lxSources: Record<string, LxSourceSpec>
  menu: ModMenuItem[]
  ui: ModUi
  pages: ModPageSpec[]
  buttons: ModBarButton[]
  tabs: ModPageTab[]
  cards: ModCard[]
  home: ModHomeSpec | null
}

export interface ModAccountCard { avatarUrl: string | null, detail: string | null, badge: string | null, expiresAt: number | null }
/** 洛雪源什么时候参与播放：平台放不了才用，还是每首都先问它 */
export type LxMode = 'fallback' | 'always'

/** 一个装着的模组。`running` 和 `allowed` 已经算上它所属的总开关，界面只看这两个 */
export interface InstalledMod {
  manifest: ModManifest
  sha256: string
  enabled: boolean
  grants: string[]
  /** 用户在登录表单里亲手填写的服务器 */
  serverHosts: string[]
  contributions: ModContributions
  halt: 'faulty' | null
  haltMessage: string
  /** 应用替用户停用的，还没有告诉过用户 */
  haltNews: boolean
  installedAt: number
  updateNotice: { log: string, url: string | null } | null
  accountName: string | null
  accountAt: number
  signedInAt: number
  accountExpired: boolean
  accountCard: ModAccountCard
  synced: string[]
  lxMode: LxMode
  quality: string | null
  downloadQuality: string | null
  bundled: boolean
  activatedAt: number
  muted: string[]
  files: string[]
  sizeBytes: number
  homeTurn: number
  running: boolean
  allowed: ModPermissionId[]
  settingsRevision: number
}

/** 装之前给用户看的 */
export interface ModPreview {
  manifest: ModManifest
  sha256: string
  files: string[]
  sizeBytes: number
  skipped: string[]
  installedVersion: string | null
  unchanged: boolean
  needsConsent: boolean
  newPermissions: string[]
  newHosts: string[]
  granted: string[]
}

export interface ModLogLine { sequence: number, at: number, level: string, message: string }
export interface ModQrCode { text: string, hint: string, ticket: unknown }
export type ModQrState = 'waiting' | 'scanned' | 'expired' | 'done'
