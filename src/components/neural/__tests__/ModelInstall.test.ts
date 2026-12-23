import { createPinia, setActivePinia } from 'pinia'
import { createSSRApp, h } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { createI18n } from 'vue-i18n'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import en from '@/i18n/en.json'
import { useNeuralModelsStore } from '@/stores/neural/models'
import { flushPromises } from '@/stores/__tests__/storeTestUtils'
import ModelInstall from '../ModelInstall.vue'

const model = { package: 'lyricAlignment', installed: false, downloading: false, sizeBytes: 10, storedBytes: 0, memoryMb: null }
const mocks = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke, Channel: class {} }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }))

/** 这个状态下显示的按钮 */
async function buttons(state: Partial<typeof model>, available = true): Promise<string[]> {
  mocks.invoke.mockResolvedValue({ available, models: [{ ...model, ...state }] })
  const pinia = createPinia()
  setActivePinia(pinia)
  useNeuralModelsStore()
  await flushPromises()
  const app = createSSRApp({ render: () => h(ModelInstall, { modelPackage: 'lyricAlignment' }) })
  app.use(pinia).use(createI18n({ legacy: false, locale: 'en', messages: { en } }))
  const html = await renderToString(app)
  return [...html.matchAll(/<button[^>]*>(.*?)<\/button>/gs)].map(([, label]) => label.replace(/<[^>]*>/g, '').trim())
}

describe('model install actions', () => {
  beforeEach(() => { mocks.invoke.mockReset() })

  it('lets an unfinished download be deleted', async () => {
    const texts = en.neural_model
    expect(await buttons({})).toEqual([expect.stringContaining('Download'), texts.import])
    expect(await buttons({ storedBytes: 4 })).toEqual([expect.stringContaining('Download'), texts.import, texts.delete_partial])
    expect(await buttons({ installed: true, storedBytes: 10 })).toEqual([texts.delete])
  })

  it('leaves only the deletion when the runtime is missing', async () => {
    const texts = en.neural_model
    expect(await buttons({ storedBytes: 4 }, false)).toEqual([texts.delete_partial])
    expect(await buttons({ installed: true, storedBytes: 10 }, false)).toEqual([texts.delete])
  })
})
