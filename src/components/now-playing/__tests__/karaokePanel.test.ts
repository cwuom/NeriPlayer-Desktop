import { createPinia, setActivePinia } from 'pinia'
import { createSSRApp, h } from 'vue'
import { renderToString } from 'vue/server-renderer'
import { createI18n } from 'vue-i18n'
import { describe, expect, it, vi } from 'vitest'
import en from '@/i18n/en.json'
import { useKaraokeStore } from '@/stores/neural/karaoke'
import { flushPromises } from '@/stores/__tests__/storeTestUtils'
import KaraokePanel from '../karaoke/KaraokePanel.vue'

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: mocks.invoke, Channel: class {} }))
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }))

async function render(available: boolean): Promise<string> {
  mocks.invoke.mockImplementation((command: string) => Promise.resolve(command === 'get_neural_support'
    ? { available, models: [{ package: 'vocalUltra', installed: true, downloading: false, sizeBytes: 10, storedBytes: 10, memoryMb: null }] }
    : null))
  const pinia = createPinia()
  setActivePinia(pinia)
  useKaraokeStore()
  await flushPromises()
  const app = createSSRApp({ render: () => h(KaraokePanel) })
  app.use(pinia).use(createI18n({ legacy: false, locale: 'en', messages: { en } }))
  return renderToString(app)
}

describe('karaoke panel', () => {
  it('says that the runtime is missing instead of blaming the model', async () => {
    const usable = await render(true)
    expect(usable).toContain(en.karaoke.status_off)
    expect(usable).not.toMatch(/type="checkbox"[^>]* disabled/)
    const broken = await render(false)
    expect(broken).toContain(en.neural_model.unavailable)
    expect(broken).toMatch(/type="checkbox"[^>]* disabled/)
  })
})
