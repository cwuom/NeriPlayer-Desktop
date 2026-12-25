// 一闪而过的：文字提示、屏幕底部的提示条、复制和提示音
import { shallowRef } from 'vue'
import i18n from '@/i18n'
import { ModFailure } from '@/modules/mods/failure'
import type { ModAsk, ModInput, ModOperations } from '@/modules/mods/host'
import type { ModSnackbar, ModSnackbarEnd } from '@/modules/mods/dialog/model'
import { readSnackbar } from '@/modules/mods/dialog/snackbar'
import { loadGlyphs } from '@/modules/mods/page/glyphs'
import { clamp, clippedText, numberOf, textOf } from '@/modules/mods/read'
import { Serial } from '@/modules/mods/page/view'
import { useToastStore } from '@/stores/toast'
import { writeClipboardText } from '@/utils/clipboard'

const MAX_TOAST = 200
const MAX_SHARED = 100_000
const MAX_SOUND_SECONDS = 10

export interface OpenSnackbar { id: number, modName: string, snackbar: ModSnackbar, finish: (end: ModSnackbarEnd) => void }
/** 正显示着的那一条。计时由画它的组件来做，鼠标停在上面、权限询问开着时先不算 */
export const modSnackbar = shallowRef<OpenSnackbar | null>(null)
const snackbars = new Serial()
let nextId = 1

function showSnackbar(snackbar: ModSnackbar, { modName, signal }: ModAsk): Promise<ModSnackbarEnd> {
  if (document.hidden || signal.aborted) return Promise.resolve('dismissed')
  return new Promise((resolve) => {
    const open: OpenSnackbar = {
      id: nextId++, modName, snackbar, finish: end => {
        if (modSnackbar.value === open) modSnackbar.value = null
        resolve(end)
      },
    }
    signal.addEventListener('abort', () => open.finish('dismissed'), { once: true })
    modSnackbar.value = open
  })
}

const say = (modName: string, message: string): void => useToastStore().show(`${modName}: ${message}`)

async function copy(input: ModInput, { modName }: ModAsk): Promise<void> {
  const text = clippedText(input.text, MAX_SHARED)
  try {
    await writeClipboardText(text)
  } catch {
    throw new ModFailure('the clipboard is not available')
  }
  say(modName, i18n.global.t('mods.copied'))
}

let playing: HTMLAudioElement | null = null

/** 一次只响一个，新的接替前面的。和正在放的歌互不影响 */
function playSound(input: ModInput): Promise<boolean> {
  const data = textOf(input.data)
  const kind = textOf(input.kind) ?? ''
  if (!data || !/^[a-z0-9]{2,5}$/.test(kind)) throw new ModFailure('cannot play the sound')
  const audio = new Audio()
  audio.volume = clamp(numberOf(input.volume) ?? 1, 0, 1)
  return new Promise((resolve, reject) => {
    audio.addEventListener('error', () => reject(new ModFailure('this computer cannot play the sound')), { once: true })
    audio.addEventListener('loadedmetadata', () => {
      if (audio.duration > MAX_SOUND_SECONDS) return reject(new ModFailure(`the sound is longer than ${MAX_SOUND_SECONDS} seconds`))
      playing?.pause()
      playing = audio
      audio.play().then(() => resolve(true), () => resolve(false))
    }, { once: true })
    audio.src = `data:audio/${SOUND_TYPES[kind] ?? kind};base64,${data}`
  })
}
const SOUND_TYPES: Record<string, string> = { mp3: 'mpeg', m4a: 'mp4', opus: 'ogg' }

export const noticeOperations: ModOperations = {
  'ui.toast': (input, { modName }) => say(modName, clippedText(input.message, MAX_TOAST)),
  'ui.snackbar': async (input, ask) => {
    const snackbar = readSnackbar(input, await loadGlyphs())
    return snackbars.run(() => showSnackbar(snackbar, ask))
  },
  'ui.copy': copy,
  // 电脑上没有系统的分享面板，复制好由用户自己去贴
  'ui.share': copy,
  'ui.sound': playSound,
}
