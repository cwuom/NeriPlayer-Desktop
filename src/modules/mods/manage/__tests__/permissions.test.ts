import { describe, expect, it } from 'vitest'
import { modOf } from '../../__tests__/fixtures'
import type { ModPermissionId, ModPreview } from '../../types'
import {
  capabilitiesOf, defaultGrants, isPermission, isPhoneOnly, mutedWishes, permissionAbout, permissionGroups, permissionLook, requestedPermissions,
} from '../permissions'

function previewOf(permissions: ModPermissionId[], over: Partial<ModPreview> = {}, hosts: string[] = []): ModPreview {
  const { manifest } = modOf({ allowed: permissions, hosts })
  return {
    manifest, sha256: '', files: [], sizeBytes: 0, skipped: [], installedVersion: null, unchanged: false, needsConsent: true,
    newPermissions: [], newHosts: [], granted: [], ...over,
  }
}

describe('permissions', () => {
  it('leaves out permissions this version does not know', () => {
    const { manifest } = modOf()
    expect(requestedPermissions({ ...manifest, permissions: ['network', 'root'] })).toEqual(['network'])
    expect(isPermission('root')).toBe(false)
    expect(permissionLook('ui.page').title).toBe('mods.permission_page')
    expect([isPhoneOnly('ui.vibrate'), isPhoneOnly('ui.page')]).toEqual([true, false])
  })

  it('puts access to any site with the ones that need a look', () => {
    const limited = modOf({ allowed: ['network', 'history.read', 'ui.page'], hosts: ['a.example'] }).manifest
    expect(permissionGroups(limited)).toEqual({ risky: ['history.read'], ordinary: ['network', 'ui.page'] })
    expect(permissionGroups({ ...limited, networkHosts: ['*'] })).toEqual({ risky: ['network', 'history.read'], ordinary: ['ui.page'] })
  })

  it('describes the network by what it can reach', () => {
    expect(permissionAbout('network', [])).toBe('mods.permission_network_desc_server')
    expect(permissionAbout('network', ['*'])).toBe('mods.permission_network_desc_any')
    expect(permissionAbout('network', ['a.example'])).toBe(permissionLook('network').about)
    expect(permissionAbout('ui.page', ['*'])).toBe('mods.permission_page_desc')
  })

  it('does not tick risky ones, or the ones that are asked for when used', () => {
    expect(defaultGrants(previewOf(['network', 'history.read', 'ui.page', 'ui.sound'], {}, ['a.example']))).toEqual(['network', 'ui.page'])
    expect(defaultGrants(previewOf(['network', 'ui.page'], {}, ['*']))).toEqual(['ui.page'])
  })

  it('keeps earlier choices on an update and leaves new permissions off', () => {
    const update = previewOf(['network', 'ui.page', 'storage'], { installedVersion: '1', granted: ['network', 'storage'], newPermissions: ['storage'] })
    expect(defaultGrants(update)).toEqual(['network'])
  })

  it('ticks everything for LX scripts, which cannot run without it', () => {
    const preview = previewOf(['network', 'source'], {}, ['*'])
    expect(defaultGrants({ ...preview, manifest: { ...preview.manifest, kind: 'lx' } })).toEqual(['network', 'source'])
  })

  it('shows only granted abilities, not the means', () => {
    const mod = modOf({ allowed: ['network', 'ui.page', 'source'], over: { grants: ['network', 'ui.page'] } })
    expect(capabilitiesOf(mod)).toEqual(['ui.page'])
  })

  it('lists muted questions that still exist', () => {
    const mod = modOf({ allowed: ['ui.sound'], over: { muted: ['ui.sound', 'ui.page', 'setting:notify', 'setting:gone'] } })
    mod.manifest.settings = [{ key: 'notify', type: 'switch', title: 'Remind me', description: '', options: [], min: 0, max: 0, step: 0 }]
    expect(mutedWishes(mod)).toEqual([
      { key: 'ui.sound', permission: 'ui.sound', setting: '' },
      { key: 'setting:notify', permission: null, setting: 'Remind me' },
    ])
  })
})
