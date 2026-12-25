// 模组的弹窗、进度和要打开的网页，还有应用自己的权限询问
import { shallowRef, triggerRef } from 'vue'
import i18n from '@/i18n'
import { openModPage } from '@/modules/mods/api'
import { ModFailure } from '@/modules/mods/failure'
import type { ModAsk, ModInput, ModOperations } from '@/modules/mods/host'
import { CONSENT_WAIT_MS, readConsent, type ConsentAnswer, type ConsentQuestion } from '@/modules/mods/dialog/consent'
import { AskDesk } from '@/modules/mods/dialog/desk'
import type { ModDialog, ModProgress, ModProgressStep } from '@/modules/mods/dialog/model'
import { readDialog, readProgress, readStep, type DialogHost } from '@/modules/mods/dialog/reader'
import { isWebAddress } from '@/modules/mods/page/fields'
import { loadGlyphs } from '@/modules/mods/page/glyphs'
import { textOf } from '@/modules/mods/read'
import type { InstalledMod } from '@/modules/mods/types'
import { modAllows, useModsStore } from '@/stores/mods'
import { pictureFor } from './pages'

/** `mod` 为空时是应用替它问的，例如要打开的网址 */
export interface DialogQuestion { modName: string, mod: InstalledMod | null, dialog: ModDialog }

export const modDialogs = new AskDesk<DialogQuestion>()
export const modConsents = new AskDesk<ConsentQuestion>()

export interface OpenProgress {
  modId: string
  mod: InstalledMod
  progress: ModProgress
  step: ModProgressStep
  handle: string
  cancel: () => void
}
/** 一个模组只有一个，后开的在上面 */
export const modProgresses = shallowRef<OpenProgress[]>([])

function modFor({ modId }: ModAsk): InstalledMod {
  const mod = useModsStore().find(modId)
  if (!mod) throw new ModFailure('mod is not running')
  return mod
}

const hostFor = async (mod: InstalledMod): Promise<DialogHost> => ({ glyph: await loadGlyphs(), picture: url => pictureFor(mod, url) })

const PLAIN: Omit<ModDialog, 'title' | 'message' | 'confirm'> = {
  items: [], fields: [], cancel: '', sheet: false, icon: null, image: null, buttons: [], page: null,
}

async function showDialog(input: ModInput, ask: ModAsk): Promise<unknown> {
  const mod = modFor(ask)
  const dialog = readDialog(input, await hostFor(mod), modAllows(mod, 'ui.page'))
  return modDialogs.ask(ask.modId, { modName: ask.modName, mod, dialog }, !!dialog.page, ask.signal)
}

/** 打开之前先给用户看完整的网址，他同意了才打开 */
export async function askToOpen(url: string, { modId, modName, signal }: ModAsk): Promise<boolean> {
  if (!isWebAddress(url)) throw new ModFailure('only http and https addresses can be opened')
  const t = i18n.global.t
  const dialog = { ...PLAIN, title: t('mods.open_page'), message: new URL(url).href, confirm: t('mods.open_page_confirm') }
  if (await modDialogs.ask(modId, { modName, mod: null, dialog }, false, signal) !== true) return false
  await openModPage(dialog.message)
  return true
}

async function askConsent(input: ModInput, ask: ModAsk): Promise<ConsentAnswer | null> {
  const question = document.hidden ? null : readConsent(useModsStore().find(ask.modId), input)
  if (!question) return null
  // 一直没人理就当作拒绝
  const timer = setTimeout(() => modConsents.open.value.find(entry => entry.content === question)?.reply('deny'), CONSENT_WAIT_MS)
  try {
    return await modConsents.ask(ask.modId, question, false, ask.signal) as ConsentAnswer | null
  } finally {
    clearTimeout(timer)
  }
}

const handleOf = (input: ModInput): string => textOf(input.handle) ?? ''
const progressOf = (modId: string, handle: string): OpenProgress | undefined =>
  modProgresses.value.find(open => open.modId === modId && open.handle === handle)
/** 窗口还没画出来时就到了的更新，画出来以后补上 */
const early = new Map<string, ModInput>()

function closeProgress(progress: OpenProgress): void {
  modProgresses.value = modProgresses.value.filter(open => open !== progress)
}

/** 用户点了取消是 true。模组自己关掉时 `signal` 中断，也要有个结果，不然这次请求一直留着 */
async function showProgress(input: ModInput, ask: ModAsk): Promise<boolean> {
  const mod = modFor(ask)
  const { modId, signal } = ask
  const progress = readProgress(input, await hostFor(mod))
  return new Promise((resolve) => {
    const missed = early.get(modId)
    const handle = handleOf(input)
    early.delete(modId)
    if (signal.aborted) return resolve(false)
    const finish = (cancelled: boolean) => { closeProgress(open); resolve(cancelled) }
    const step = missed && handleOf(missed) === handle ? readStep(progress.first, missed) : progress.first
    const open: OpenProgress = { modId, mod, progress, step, handle, cancel: () => finish(true) }
    modProgresses.value = [...modProgresses.value.filter(one => one.modId !== modId), open]
    signal.addEventListener('abort', () => finish(false), { once: true })
  })
}

function updateProgress(input: ModInput, { modId }: ModAsk): boolean {
  const open = progressOf(modId, handleOf(input))
  // 写错的数当场就说，不等窗口
  const step = readStep(open?.step ?? { value: null, message: '' }, input)
  if (!open) {
    early.set(modId, input)
    return false
  }
  open.step = step
  triggerRef(modProgresses)
  return true
}

export const dialogOperations: ModOperations = {
  'ui.dialog': showDialog,
  'ui.open': (input, ask) => askToOpen(textOf(input.url) ?? '', ask),
  'app.consent': askConsent,
  'ui.progress': showProgress,
  'ui.progress.update': updateProgress,
}
