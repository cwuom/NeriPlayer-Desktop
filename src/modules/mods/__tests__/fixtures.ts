import type { InstalledMod, ModContributions, ModLook, ModPermissionId } from '../types'

const look = (): ModLook => ({ background: null, effects: {}, texts: {}, icons: {}, theme: null, coverMotion: null })

interface Options {
  id?: string
  allowed?: ModPermissionId[]
  hosts?: string[]
  contributions?: Partial<ModContributions>
  over?: Partial<InstalledMod>
}

/** 一个装好、打开着的模组 */
export function modOf({ id = 'com.example.test', allowed = [], hosts = [], contributions = {}, over = {} }: Options = {}): InstalledMod {
  return {
    manifest: {
      id, kind: 'neri', name: 'Test', version: '1.0.0', author: '', description: '', homepage: '', updateUrl: '',
      api: 1, permissions: allowed, networkHosts: hosts, settings: [], icon: '', color: '',
    },
    sha256: 'a'.repeat(64), enabled: true, grants: allowed, serverHosts: [],
    contributions: {
      events: [], hooks: [], source: null, lxSources: {}, menu: [], ui: { ...look(), schedule: [] },
      pages: [], buttons: [], tabs: [], cards: [], home: null, ...contributions,
    },
    halt: null, haltMessage: '', haltNews: false, installedAt: 0, updateNotice: null,
    accountName: null, accountAt: 0, signedInAt: 0, accountExpired: false,
    accountCard: { avatarUrl: null, detail: null, badge: null, expiresAt: null },
    synced: [], lxMode: 'fallback', quality: null, downloadQuality: null, bundled: false, activatedAt: 0,
    muted: [], files: [], sizeBytes: 0, homeTurn: 0, running: true, allowed, settingsRevision: 0, ...over,
  }
}
