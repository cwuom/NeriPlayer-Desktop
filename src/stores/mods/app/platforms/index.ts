import { ModFailure } from '@/modules/mods/failure'
import type { PlatformAccount } from './account'
import { bilibiliAccount } from './bilibili'
import { neteaseAccount } from './netease'
import { youtubeAccount } from './youtube'

export const PLATFORMS: readonly PlatformAccount[] = [neteaseAccount, bilibiliAccount, youtubeAccount]

export function platformNamed(id: string): PlatformAccount {
  const platform = PLATFORMS.find(item => item.id === id)
  if (!platform) throw new ModFailure(`there is no platform called ${id}, use one of ${PLATFORMS.map(item => item.id).join(', ')}`)
  return platform
}

export function signedInTo(id: string): PlatformAccount {
  const platform = platformNamed(id)
  if (!platform.signedIn()) throw new ModFailure(`not signed in to ${id}`)
  return platform
}
