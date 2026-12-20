// @vitest-environment happy-dom
import { readFileSync } from 'node:fs'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick, reactive, type App } from 'vue'
import { createI18n } from 'vue-i18n'

const github = { backend: 'github', target: 'owner/repo', fingerprint: 'a'.repeat(64), sourceProtocol: 4, targetProtocol: 5 }
const webdav = { backend: 'webdav', target: 'https://example.test/', fingerprint: 'b'.repeat(64), sourceProtocol: 0, targetProtocol: 5 }
const sync = reactive({
  pendingProtocolUpgrade: null as typeof github | null,
  upgradeError: null as string | null,
  isSyncing: false,
  approveProtocolUpgrade: vi.fn(),
  postponeProtocolUpgrade: vi.fn(),
})
vi.mock('@/stores/sync', () => ({ useSyncStore: () => sync }))

let app: App | null = null
beforeEach(async () => {
  sync.pendingProtocolUpgrade = null
  sync.upgradeError = null
  vi.clearAllMocks()
  const { default: SyncUpgradeDialog } = await import('@/components/SyncUpgradeDialog.vue')
  app = createApp(SyncUpgradeDialog)
  app.use(createI18n({
    legacy: false, locale: 'en', missingWarn: false, fallbackWarn: false,
    messages: { en: { settings: { sync_upgrade_message: '{provider} data' } } },
  }))
  app.mount(document.body.appendChild(document.createElement('div')))
})
afterEach(() => {
  app?.unmount()
  app = null
  document.body.innerHTML = ''
})

const dialog = () => document.querySelector('[role="dialog"]')
const buttons = () => [...document.querySelectorAll<HTMLButtonElement>('.dialog-actions button')]
const checkbox = () => document.querySelector<HTMLInputElement>('input[type="checkbox"]')!

describe('SyncUpgradeDialog', () => {
  it('is mounted at the app root so an automatic sync can ask from any page', () => {
    expect(readFileSync('src/App.vue', 'utf8')).toContain('<SyncUpgradeDialog />')
  })

  it('upgrades only after the user confirms that every device is updated', async () => {
    expect(dialog()).toBeNull()
    sync.pendingProtocolUpgrade = github
    await nextTick()
    expect(dialog()?.textContent).toContain('GitHub data')

    const [later, confirm] = buttons()
    confirm!.click()
    expect(sync.approveProtocolUpgrade).not.toHaveBeenCalled()
    checkbox().click()
    await nextTick()
    confirm!.click()
    expect(sync.approveProtocolUpgrade).toHaveBeenCalledWith(true)
    later!.click()
    expect(sync.postponeProtocolUpgrade).toHaveBeenCalledOnce()
  })

  it('asks for the checkbox again when another confirmation replaces the current one', async () => {
    sync.pendingProtocolUpgrade = github
    await nextTick()
    checkbox().click()
    await nextTick()
    expect(checkbox().checked).toBe(true)

    sync.pendingProtocolUpgrade = webdav
    sync.upgradeError = 'the cloud data changed'
    await nextTick()
    expect(checkbox().checked).toBe(false)
    expect(dialog()?.textContent).toContain('WebDAV data')
    expect(document.querySelector('[role="alert"]')?.textContent).toBe('the cloud data changed')
  })
})
