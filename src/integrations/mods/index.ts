// 模组系统接到主窗口上：听后端转来的请求和变化。没有装模组时只有三个监听，别的什么都不做
import { watch, type Ref } from 'vue'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { isTauri } from '@tauri-apps/api/core'
import i18n from '@/i18n'
import { answerMod, refuseMod } from '@/modules/mods/api'
import { toModFailure } from '@/modules/mods/failure'
import { runModOperation } from '@/modules/mods/host'
import { useModsStore } from '@/stores/mods'
import { installModAccountSync } from '@/stores/mods/accountSync'
import { installModApp } from '@/stores/mods/app'
import { installModLook } from '@/stores/mods/look'
import { installModMusic } from '@/stores/mods/music'
import { installModScreen } from '@/stores/mods/screen'
import { createLogger } from '@/utils/logger'

const log = createLogger('mods')

/** `input` 是 JSON 文字，见 src-tauri/src/mods/bridge.rs */
interface ModRequest { id: number, modId: string, modName: string, operation: string, input: string }

const asked = new Map<number, AbortController>()

async function answer({ id, modId, modName, operation, input }: ModRequest): Promise<void> {
  const controller = new AbortController()
  asked.set(id, controller)
  try {
    const value = await runModOperation(operation, JSON.parse(input), { modId, modName, signal: controller.signal })
    if (!controller.signal.aborted) await answerMod(id, value)
  } catch (error) {
    if (controller.signal.aborted) return
    const { message, code } = toModFailure(error)
    await refuseMod(id, { message, code })
  } finally {
    asked.delete(id)
  }
}

/** 返回的函数在主窗口卸载时调用 */
export async function installMods(): Promise<() => void> {
  if (!isTauri() && !import.meta.env.DEV) return () => {}
  const mods = useModsStore()
  const stops: UnlistenFn[] = [installModScreen(), installModLook(), installModMusic(), installModApp(), installModAccountSync()]
  stops.push(...await Promise.all([
    listen<ModRequest>('mod-request', ({ payload }) => {
      answer(payload).catch(error => log.warn(`${payload.operation} was not answered:`, error))
    }),
    listen<number>('mod-cancel', ({ payload }) => asked.get(payload)?.abort()),
    listen('mod-changed', () => { void mods.refresh() }),
  ]))
  const locale = i18n.global.locale as unknown as Ref<string>
  await mods.connect(locale.value)
  stops.push(watch(locale, language => { void mods.speak(language) }))
  return () => {
    stops.forEach(stop => stop())
    asked.forEach(controller => controller.abort())
  }
}
