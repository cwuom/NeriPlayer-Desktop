// 收进应用收藏里的模组歌单、专辑和歌手。来源写成 `mod-playlist:<模组>`，和手机端同步的是同一份
import type { FavoritePlaylist } from '@/modules/library/favoriteArtists'
import type { ModCollectionKind, ModTarget } from './collections'

export type ModFavoriteSource = `mod-${ModCollectionKind}:${string}`
const SOURCE = /^mod-(playlist|album|artist):(.+)$/

export function modFavoriteTarget(favorite: Pick<FavoritePlaylist, 'source' | 'browseId' | 'name' | 'coverUrl' | 'trackCount' | 'subtitle'>): ModTarget | null {
  const [, kind, modId] = SOURCE.exec(favorite.source) ?? []
  if (!modId || !favorite.browseId) return null
  return {
    modId, kind: kind as ModCollectionKind, id: favorite.browseId, title: favorite.name, subtitle: favorite.subtitle,
    coverUrl: favorite.coverUrl, songCount: favorite.trackCount || null,
  }
}

/** 交给后端的样子，平台的编号放在 browseId 里 */
export const modFavoriteInput = ({ modId, kind, id, title, subtitle, coverUrl, songCount }: ModTarget) => ({
  source: `mod-${kind}:${modId}` as ModFavoriteSource, id: '', name: title, coverUrl, trackCount: songCount ?? 0, browseId: id,
  subtitle: subtitle || undefined,
})
