// 浏览器预览里的模组后端：列表、设置、安装和登录都能点，用来看界面。装着哪些在 previewModList.ts，
// 页面的内容在 previewModPages.ts，音源的内容在 previewModSources.ts。
// 从链接安装时，地址里带 broken 会打不开，带 other 是另一个模组；示例音乐的更新地址给出一个多要权限的新版本
import { emit } from '@tauri-apps/api/event'
import type { InstalledMod, ModLogLine, ModPermissionId, ModPreview, ModQrState, ModSettings } from '@/modules/mods/types'
import { clockMod, previewModList } from './previewModList'
import { answerModPage } from './previewModPages'
import { answerModSource } from './previewModSources'

type Args = Record<string, unknown>

const LX = 'neri.lx'
const HALT_SEEN = 'preview:mod-halt-seen'
const STEP_MS = 250
const WEB_MS = 60_000

const wait = (ms: number) => new Promise<void>(resolve => { setTimeout(resolve, ms) })

let mods = previewModList()
let offered: InstalledMod | null = null
let installs = 0
let finishWeb: ((name: string | null) => void) | null = null
const settings = new Map<string, ModSettings>()
const logs = new Map<string, ModLogLine[]>()
const storage = new Map<string, number>([['com.example.preview', 53_248], ['com.example.music', 1_572_864]])
const scans = new Map<string, number>()

const find = (id: unknown): InstalledMod | undefined => mods.find(mod => mod.manifest.id === id)

/** 总开关关着时，洛雪脚本都不运行 */
function settle(list: InstalledMod[]): InstalledMod[] {
  const hostOn = list.some(mod => mod.manifest.id === LX && mod.enabled)
  return list.map(mod => ({
    ...mod,
    running: mod.enabled && mod.halt === null && (mod.manifest.kind !== 'lx' || hostOn),
    allowed: mod.grants as ModPermissionId[],
    haltNews: mod.halt !== null && localStorage.getItem(HALT_SEEN) === null,
  }))
}

function publish(list: InstalledMod[]): null {
  mods = settle(list)
  void emit('mod-changed')
  return null
}

const change = (id: unknown, over: (mod: InstalledMod) => Partial<InstalledMod>): null =>
  publish(mods.map(mod => (mod.manifest.id === id ? { ...mod, ...over(mod) } : mod)))

function write(id: string, level: string, message: string): null {
  const known = logs.get(id) ?? []
  logs.set(id, [...known, { sequence: known.length + 1, at: Date.now(), level, message }])
  return null
}

/** 和真的后端一样，模组的回答是 JSON 文字 */
function called(args: Args): string {
  const [modId, method] = [String(args.modId), String(args.method)]
  const input = JSON.parse(String(args.input ?? 'null')) as Args | null
  return JSON.stringify(answerModPage(modId, method, input) ?? answerModSource(modId, method, input) ?? null)
}

// ---------- 安装 ----------

function newerMusic(): InstalledMod | null {
  const mod = find('com.example.music')
  if (!mod) return null
  const { manifest } = mod
  return {
    ...mod,
    manifest: {
      ...manifest, version: '2.1.0', permissions: [...manifest.permissions, 'history.read', 'ui.page'],
      networkHosts: [...manifest.networkHosts, 'stats.example.com'],
    },
    files: ['manifest.json', 'main.js', 'sign.js'],
  }
}

function modAt(value: string): InstalledMod {
  if (value.includes('broken')) throw { problem: 'missingName', detail: '' }
  if (value.includes('music.example.com')) return newerMusic() ?? clockMod()
  return clockMod()
}

function modIn(text: string): InstalledMod {
  if (!text.trimStart().startsWith('/*')) throw { problem: 'missingHeader', detail: '' }
  return clockMod()
}

async function inspect({ origin }: Args): Promise<ModPreview> {
  const { type, value } = origin as { type: string, value: string }
  await wait(STEP_MS)
  const mod = type === 'text' ? modIn(value) : modAt(value)
  const old = find(mod.manifest.id)
  const added = (now: string[], before?: string[]) => (before ? now.filter(item => !before.includes(item)) : [])
  offered = mod
  return {
    manifest: mod.manifest, sha256: String(++installs).padStart(64, '0'), files: mod.files, sizeBytes: mod.sizeBytes,
    skipped: type === 'path' ? ['notes/readme.psd'] : [], installedVersion: old?.manifest.version ?? null,
    unchanged: old?.manifest.version === mod.manifest.version, needsConsent: true,
    newPermissions: added(mod.manifest.permissions, old?.manifest.permissions),
    newHosts: added(mod.manifest.networkHosts, old?.manifest.networkHosts), granted: old?.grants ?? [],
  }
}

async function install({ granted }: Args): Promise<InstalledMod> {
  await wait(STEP_MS)
  if (!offered) throw { message: 'nothing to install', code: null }
  const old = find(offered.manifest.id)
  const wanted = granted as string[]
  const grants = old ? [...new Set([...old.grants, ...wanted])] : wanted
  const mod: InstalledMod = { ...offered, grants, updateNotice: null, installedAt: Date.now() }
  offered = null
  publish([mod, ...mods.filter(({ manifest }) => manifest.id !== mod.manifest.id)])
  return find(mod.manifest.id) ?? mod
}

function uninstall({ modId }: Args): null {
  settings.delete(String(modId))
  storage.delete(String(modId))
  logs.delete(String(modId))
  return publish(mods.filter(mod => mod.manifest.id !== modId))
}

// ---------- 设置 ----------

function settingsOf({ modId }: Args): string {
  const declared = find(modId)?.manifest.settings ?? []
  const defaults = Object.fromEntries(declared.flatMap(({ key, default: value }) => (value === undefined ? [] : [[key, value]])))
  return JSON.stringify({ ...defaults, ...settings.get(String(modId)) })
}

/** 页面标题写成 fail 时存不进去，看得到退回原来的样子 */
async function saveSetting({ modId, key, value }: Args): Promise<null> {
  await wait(STEP_MS)
  const parsed = JSON.parse(String(value)) as ModSettings[string]
  if (parsed === 'fail') throw { message: 'the value was refused', code: null }
  settings.set(String(modId), { ...settings.get(String(modId)), [String(key)]: parsed })
  write(String(modId), 'i', `${String(key)} = ${String(value)}`)
  return change(modId, mod => ({ settingsRevision: mod.settingsRevision + 1 }))
}

// ---------- 登录 ----------

function signedIn(modId: unknown, name: string, serverHosts: string[] = []): string {
  change(modId, () => ({
    accountName: name, accountAt: Date.now(), signedInAt: Date.now(), accountExpired: false, serverHosts,
    accountCard: { avatarUrl: null, detail: '关注了 12 位歌手', badge: '会员', expiresAt: Date.now() + 2_592_000_000 },
  }))
  return name
}

async function login({ modId, values, serverHosts }: Args): Promise<string> {
  const { name, password } = values as Record<string, string>
  await wait(STEP_MS * 2)
  if (password === 'wrong') throw { message: '账号或者密码不对', code: null }
  return signedIn(modId, name || '小满', serverHosts as string[])
}

/** 第三次问变成已扫码，第五次登录好 */
function checkQr({ modId }: Args): ModQrState {
  const turn = (scans.get(String(modId)) ?? 0) + 1
  scans.set(String(modId), turn)
  if (turn < 3) return 'waiting'
  if (turn < 5) return 'scanned'
  signedIn(modId, '小满')
  return 'done'
}

async function loginOnWeb({ modId }: Args): Promise<string | null> {
  const name = await new Promise<string | null>((resolve) => {
    finishWeb = resolve
    setTimeout(() => resolve(null), WEB_MS)
  })
  finishWeb = null
  return name === null ? null : signedIn(modId, name)
}

const logout = ({ modId }: Args): null => change(modId, () => ({
  accountName: null, accountExpired: false, accountCard: { avatarUrl: null, detail: null, badge: null, expiresAt: null },
}))

// ---------- 首页和其余的 ----------

const chooseHome = ({ modId }: Args): null => publish(mods.map(mod => ({
  ...mod, homeTurn: mod.manifest.id === modId ? 1 : mod.contributions.home ? -1 : 0,
})))

function haltsSeen(): null {
  localStorage.setItem(HALT_SEEN, '1')
  return publish(mods)
}

const COMMANDS: Record<string, (args: Args) => unknown> = {
  mod_connect: () => { mods = settle(mods); return mods },
  mod_list: () => mods,
  mod_call: called,
  mod_tapped: called,
  mod_mark_media: ({ modId, urls }) => (urls as string[]).map(url => `${url.split('#')[0]}#neri-mod=${String(modId)}`),
  mod_open_page: ({ url }) => { window.open(String(url), '_blank', 'noopener'); return null },
  mod_inspect: inspect,
  mod_discard: () => { offered = null; return null },
  mod_install: install,
  mod_uninstall: uninstall,
  mod_export_name: ({ modId }) => `${String(modId)}-${find(modId)?.manifest.version}.${find(modId)?.files.length ? 'zip' : 'js'}`,
  mod_source: ({ modId }) => `/**\n * @neri 1\n * @id ${String(modId)}\n * @name ${find(modId)?.manifest.name}\n */\n\nconsole.log('hello')\n`,
  mod_set_enabled: ({ modId, enabled }) => change(modId, () => ({ enabled: enabled === true, halt: null, haltMessage: '' })),
  mod_disable_all: () => publish(mods.map(mod => ({ ...mod, enabled: false }))),
  mod_set_granted: ({ modId, permission, granted }) => change(modId, mod => ({
    grants: granted ? [...new Set([...mod.grants, String(permission)])] : mod.grants.filter(id => id !== permission),
  })),
  mod_ask_again: ({ modId, key }) => change(modId, mod => ({ muted: mod.muted.filter(muted => muted !== key) })),
  mod_set_lx_mode: ({ mode }) => change(LX, () => ({ lxMode: mode === 'always' ? 'always' : 'fallback' })),
  mod_set_quality: ({ modId, download, level }) =>
    change(modId, () => (download ? { downloadQuality: level as string | null } : { quality: level as string | null })),
  mod_set_synced: ({ modId, sync, on }) => change(modId, mod => {
    const others = mod.synced.filter(name => name !== sync)
    return { synced: on ? [...others, String(sync)] : others }
  }),
  mod_likes: () => null,
  mod_keep_likes: () => null,
  mod_choose_home: chooseHome,
  mod_halts_seen: haltsSeen,
  mod_settings: settingsOf,
  mod_set_setting: saveSetting,
  mod_press_setting: ({ modId, key }) => write(String(modId), 'i', `pressed ${String(key)}`),
  mod_storage_size: ({ modId }) => storage.get(String(modId)) ?? 0,
  mod_clear_storage: ({ modId }) => { storage.delete(String(modId)); return null },
  mod_logs: ({ modId }) => logs.get(String(modId)) ?? [],
  mod_clear_logs: ({ modId }) => { logs.delete(String(modId)); return null },
  mod_report: ({ modId, level, message }) => write(String(modId), String(level), String(message)),
  mod_login: login,
  mod_login_qr: ({ modId }) => {
    scans.set(String(modId), 0)
    return { text: 'https://music.example.com/qr/preview', hint: '用示例音乐的手机应用扫码，几秒后会自己登录好', ticket: 1 }
  },
  mod_login_check: checkQr,
  mod_login_web: loginOnWeb,
  mod_login_web_confirm: () => { finishWeb?.('小满'); return null },
  mod_logout: logout,
}

/** 选文件和存文件的窗口在浏览器里没有，直接当成选好了 */
function chosenFile(cmd: string, args: Args): string | undefined {
  const { filters = [], defaultPath = '' } = (args.options ?? {}) as { filters?: Array<{ extensions: string[] }>, defaultPath?: string }
  const forMods = filters.some(({ extensions }) => extensions.includes('zip') || extensions.includes('js'))
  if (!forMods) return undefined
  if (cmd === 'plugin:dialog|open') return '/preview/clock.zip'
  return cmd === 'plugin:dialog|save' ? `/preview/${defaultPath}` : undefined
}

export function respondMods(cmd: string, args: Args = {}): unknown {
  if (cmd.startsWith('plugin:dialog|')) return chosenFile(cmd, args)
  if (!cmd.startsWith('mod_')) return undefined
  return COMMANDS[cmd]?.(args) ?? null
}
