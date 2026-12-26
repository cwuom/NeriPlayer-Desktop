// @vitest-environment happy-dom
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, type App } from 'vue'
import { createI18n } from 'vue-i18n'
import en from '@/i18n/en.json'
import { MemoryStorage } from '@/modules/__tests__/memoryStorage'
import GitHubProxySettings from '@/components/settings/update/GitHubProxySettings.vue'
import { useGitHubProxyStore } from '@/stores/update/githubProxy'

const invoke = vi.hoisted(() => vi.fn(async () => undefined))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
vi.mock('@/utils/logger', () => ({
  createLogger: () => ({ trace() {}, debug() {}, info() {}, warn() {}, error() {} }),
}))

let app: App | null = null

beforeEach(() => {
  vi.stubGlobal('localStorage', new MemoryStorage())
  invoke.mockClear()
  const pinia = createPinia()
  setActivePinia(pinia)
  app = createApp(GitHubProxySettings)
  app.use(pinia)
  app.use(createI18n({ legacy: false, locale: 'en', messages: { en } }))
  app.mount(document.body.appendChild(document.createElement('div')))
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
})

const toggle = () => document.querySelector<HTMLInputElement>('.m3-switch input')!
const dialog = () => document.querySelector('[role="dialog"]')
const actions = () => [...document.querySelectorAll<HTMLButtonElement>('.dialog-actions button')]
const chips = () => [...document.querySelectorAll<HTMLButtonElement>('.m3-chip')]
const addressRow = () => document.querySelector<HTMLButtonElement>('.address-row')

async function openAddress() {
  addressRow()!.click()
  await nextTick()
}

async function type(text: string) {
  const input = document.querySelector<HTMLInputElement>('.m3-input input')!
  input.value = text
  input.dispatchEvent(new Event('input'))
  await nextTick()
}

describe('GitHub proxy setting', () => {
  it('turns on only after the user has read who runs the proxies', async () => {
    const proxy = useGitHubProxyStore()
    toggle().click()
    await nextTick()
    expect(toggle().checked).toBe(false)
    expect(proxy.enabled).toBe(false)
    expect(dialog()!.textContent).toContain('gh-proxy.com, gh-proxy.org')

    actions()[0]!.click()
    await nextTick()
    expect(proxy.enabled).toBe(false)
    expect(invoke).not.toHaveBeenCalled()

    toggle().click()
    await nextTick()
    actions()[1]!.click()
    await nextTick()
    expect(proxy.enabled).toBe(true)
    expect(toggle().checked).toBe(true)
    expect(addressRow()!.textContent).toContain('Automatic: gh-proxy.com, gh-proxy.org')
  })

  it('turns off at once', async () => {
    const proxy = useGitHubProxyStore()
    proxy.setEnabled(true)
    await nextTick()
    toggle().click()
    await nextTick()
    expect(proxy.enabled).toBe(false)
    expect(dialog()).toBeNull()
  })

  it('takes a custom https address and can go back to automatic', async () => {
    const proxy = useGitHubProxyStore()
    proxy.setEnabled(true)
    await nextTick()
    await openAddress()
    chips()[1]!.click()
    await nextTick()
    // 还没填就不能保存，但也不急着报错
    expect(actions()[1]!.getAttribute('aria-disabled')).toBe('true')
    expect(document.querySelector('[role="alert"]')).toBeNull()

    await type('http://proxy.example.com')
    expect(document.querySelector('[role="alert"]')!.textContent).toContain('starts with https')
    actions()[1]!.click()
    expect(proxy.address).toBe('')

    await type('proxy.example.com/gh')
    actions()[1]!.click()
    await nextTick()
    expect(proxy.address).toBe('https://proxy.example.com/gh/')
    expect(addressRow()!.textContent).toContain('https://proxy.example.com/gh/')

    await openAddress()
    expect(document.querySelector<HTMLInputElement>('.m3-input input')!.value).toBe('https://proxy.example.com/gh/')
    chips()[0]!.click()
    await nextTick()
    actions()[1]!.click()
    await nextTick()
    expect(proxy.address).toBe('')
  })
})
