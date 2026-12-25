// 从前后两份收藏里看出哪几首是刚收藏的，哪几首是刚取消的
/** 一次变得比这还多的是同步或者导入，不逐首告诉模组 */
const MAX_CHANGES = 20

export interface FavoriteChange<T> { song: T, favorite: boolean }

export function favoriteChanges<T extends { id: string }>(before: readonly T[], after: readonly T[]): FavoriteChange<T>[] {
  const missing = (songs: readonly T[], from: readonly T[]) => {
    const known = new Set(from.map(({ id }) => id))
    return songs.filter(({ id }) => !known.has(id))
  }
  const changes = [
    ...missing(after, before).map(song => ({ song, favorite: true })), ...missing(before, after).map(song => ({ song, favorite: false })),
  ]
  return changes.length > MAX_CHANGES ? [] : changes
}
