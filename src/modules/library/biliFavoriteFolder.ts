import { invoke } from '@tauri-apps/api/core'
import { asArray, asRecord, dig, type JsonRecord } from '@/utils/json'

/** 收藏夹归属 id：接口给数字或字符串，其它形态视为缺失 */
export function biliOwnerId(value: unknown): string | number | undefined {
  return typeof value === 'number' || typeof value === 'string' ? value : undefined
}

// 收藏夹详情翻页的安全上限
const MAX_FAVORITE_FOLDER_PAGES = 50

export interface BiliFavoriteFolderContents {
  /** 收藏夹头部：标题、封面、计数和归属 mid / fid */
  info: JsonRecord
  medias: unknown[]
  /** 翻到安全上限仍有下一页，只拿到了前面一部分 */
  capped: boolean
}

/** 第 1 页的 data.info 带齐标题和归属时才能直接当头部用 */
function favoriteFolderHeader(page: unknown): JsonRecord | null {
  const info = asRecord(dig(page, 'data', 'info'))
  if (!info || !String(info.title ?? '').trim()) return null
  const owner = biliOwnerId(info.mid ?? dig(info, 'upper', 'mid'))
  return owner !== undefined && biliOwnerId(info.fid) !== undefined ? info : null
}

/**
 * 打开收藏夹直接请求第 1 页，头部取它的 data.info，不再先串行请求 folder/info（对齐 Android）；
 * info 缺归属时才回退 folder/info，免得自建 / 订阅判定退化。isCurrent 变为 false 时放弃并返回 null
 */
export async function loadBiliFavoriteFolder(
  mediaId: number,
  isCurrent: () => boolean,
  onHeader: (info: JsonRecord) => void,
): Promise<BiliFavoriteFolderContents | null> {
  const first = await invoke<unknown>('get_bili_favorite_items', { mediaId, page: 1 })
  if (!isCurrent()) return null
  let info = favoriteFolderHeader(first)
  if (!info) {
    const fallback = await invoke<unknown>('get_bili_fav_folder_info', { mediaId })
    if (!isCurrent()) return null
    info = asRecord(dig(fallback, 'data')) ?? {}
  }
  onHeader(info)
  const medias = [...asArray(dig(first, 'data', 'medias'))]
  let hasMore = Boolean(dig(first, 'data', 'has_more'))
  for (let page = 2; hasMore && page <= MAX_FAVORITE_FOLDER_PAGES; page++) {
    const data = await invoke<unknown>('get_bili_favorite_items', { mediaId, page })
    if (!isCurrent()) return null
    medias.push(...asArray(dig(data, 'data', 'medias')))
    hasMore = Boolean(dig(data, 'data', 'has_more'))
  }
  return { info, medias, capped: hasMore }
}
