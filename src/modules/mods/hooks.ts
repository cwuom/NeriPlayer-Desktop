// 应用问模组的地方：没有模组订阅时马上返回，不构造内容，也不联系后端
import { callMod, emitToMods, reportToMod } from './api'
import { toModFailure } from './failure'
import type { InstalledMod, ModPermissionId } from './types'

/** 每个钩子要的权限和等多久，和 Android 一样。只用来通知的没有时限 */
const HOOKS: Record<string, { permission: ModPermissionId, timeoutMs?: number }> = {
  'player.track': { permission: 'player.read' },
  'player.state': { permission: 'player.read' },
  'player.finished': { permission: 'player.read' },
  'player.completed': { permission: 'player.read' },
  'player.error': { permission: 'player.read' },
  'player.seeked': { permission: 'player.read' },
  'player.mode': { permission: 'player.read' },
  'player.quality': { permission: 'player.read' },
  'queue.changed': { permission: 'player.read' },
  'lyrics.line': { permission: 'player.read' },
  'lyrics.word': { permission: 'player.read' },
  'audio.analysis': { permission: 'player.read' },
  'output.changed': { permission: 'player.read' },
  'volume.changed': { permission: 'player.read' },
  'timer.changed': { permission: 'player.read' },
  'library.changed': { permission: 'library.read' },
  'library.favorite': { permission: 'library.read' },
  'download.finished': { permission: 'downloads' },
  'network.changed': { permission: 'device.state' },
  'power.changed': { permission: 'device.state' },
  'app.visible': { permission: 'device.state' },
  'app.theme': { permission: 'device.state' },
  'app.started': { permission: 'device.state' },
  'playback.resolve': { permission: 'playback.modify', timeoutMs: 15_000 },
  'playback.quality': { permission: 'playback.modify', timeoutMs: 2_000 },
  'playback.limited': { permission: 'playback.modify', timeoutMs: 3_000 },
  'player.beforePlay': { permission: 'playback.modify', timeoutMs: 3_000 },
  'player.beforeNext': { permission: 'playback.modify', timeoutMs: 15_000 },
  'player.recover': { permission: 'playback.modify', timeoutMs: 5_000 },
  'queue.transform': { permission: 'playback.modify', timeoutMs: 10_000 },
  'queue.ending': { permission: 'playback.modify', timeoutMs: 15_000 },
  'lyrics.load': { permission: 'lyrics.modify', timeoutMs: 15_000 },
  'search.query': { permission: 'search.modify', timeoutMs: 3_000 },
  'search.results': { permission: 'search.modify', timeoutMs: 5_000 },
  'playlist.load': { permission: 'lists.modify', timeoutMs: 10_000 },
  'recommend.results': { permission: 'lists.modify', timeoutMs: 5_000 },
  'cover.load': { permission: 'metadata.modify', timeoutMs: 15_000 },
  'metadata.load': { permission: 'metadata.modify', timeoutMs: 15_000 },
  'notification.text': { permission: 'metadata.modify', timeoutMs: 2_000 },
  'download.before': { permission: 'downloads', timeoutMs: 5_000 },
  'download.tags': { permission: 'downloads', timeoutMs: 10_000 },
  'history.record': { permission: 'history.modify', timeoutMs: 5_000 },
  'share.text': { permission: 'ui.share', timeoutMs: 3_000 },
}

let running: () => readonly InstalledMod[] = () => []

/** `source` 是开着的模组，按装上的先后。由 `@/stores/mods/music` 接上 */
export function setHookSubscribers(source: () => readonly InstalledMod[]): void {
  running = source
}

function subscribes(mod: InstalledMod, hook: string): boolean {
  const { events, hooks } = mod.contributions
  const permission = HOOKS[hook]?.permission
  return mod.running && !!permission && mod.allowed.includes(permission) && (hooks.includes(hook) || events.includes(hook))
}

/** 订阅了 `hook` 的模组，按先后顺序 */
export const hookListeners = (hook: string): InstalledMod[] => running().filter(mod => subscribes(mod, hook))
export const hasHook = (hook: string): boolean => running().some(mod => subscribes(mod, hook))

/** 等回答的工夫，用户可能关掉了它或者收回了权限，所以轮到它和它答完都要再看一眼 */
const current = (modId: string, hook: string): InstalledMod | null =>
  hookListeners(hook).find(mod => mod.manifest.id === modId) ?? null

function reportFailure(modId: string, hook: string, error: unknown): void {
  const { message, at } = toModFailure(error)
  const where = at ? ` (${at.file}:${at.line})` : ''
  reportToMod(modId, 'w', `${hook} failed: ${message}${where}`).catch(() => {})
}

/** 只跳过出错的那一个，它没有回答、答得太晚或者不再订阅时是 null */
async function ask<T>(
  modId: string, hook: string, question: () => unknown, read: (mod: InstalledMod, answer: unknown) => T | Promise<T>,
): Promise<T | null> {
  if (!current(modId, hook)) return null
  try {
    const answer = await callMod(modId, hook, question(), { timeoutMs: HOOKS[hook]?.timeoutMs })
    const mod = answer == null ? null : current(modId, hook)
    return mod && await read(mod, answer)
  } catch (error) {
    reportFailure(modId, hook, error)
    return null
  }
}

const listenerIds = (hook: string): string[] => hookListeners(hook).map(mod => mod.manifest.id)

/**
 * 依次交给每个订阅者，后一个看到的是前一个改过的。没有改动时返回传进来的那个对象
 *
 * `question` 把当前的内容写成给模组看的样子。`read` 把回答并进当前内容，回答的形状不对时可以抛出，也可以原样返回。
 * 改过内容的模组在后面的还没答完时被收回了权限，就分不清哪些是它改的，整个退回原来的
 */
export async function foldHook<T>(
  hook: string, value: T, read: (mod: InstalledMod, current: T, answer: unknown) => T | Promise<T>,
  question: (current: T) => unknown = given => given,
): Promise<T> {
  let result = value
  const changedBy: string[] = []
  for (const modId of listenerIds(hook)) {
    const before = result
    const changed = await ask(modId, hook, () => question(before), async (mod, answer) => ({ value: await read(mod, before, answer) }))
    if (!changed || changed.value === before) continue
    result = changed.value
    changedBy.push(modId)
  }
  return changedBy.every(modId => current(modId, hook)) ? result : value
}

/** 逐个询问，返回第一个能用的回答。`read` 返回 null 或者抛出时接着问下一个 */
export async function firstHookAnswer<T>(
  hook: string, value: unknown, read: (mod: InstalledMod, answer: unknown) => T | null | Promise<T | null>,
): Promise<T | null> {
  for (const modId of listenerIds(hook)) {
    const answer = await ask(modId, hook, () => value, read)
    // 读回答时可能还要去找歌，找完再看一眼
    if (answer != null && current(modId, hook)) return answer
  }
  return null
}

/** 只通知，不等它们处理。内容要费工夫准备时传一个函数，没有人订阅就不会调用 */
export function emitHook(hook: string, value: unknown): void {
  if (!hasHook(hook)) return
  const content: unknown = typeof value === 'function' ? (value as () => unknown)() : value
  emitToMods(hook, content).catch(() => {})
}
