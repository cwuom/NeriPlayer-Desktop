// 下载清单里给模组看的几项。看不到文件在哪里
export interface DownloadFacts {
  title: string
  artist: string
  album: string
  filePath: string
  fileSize: number
  downloadedAt: number
}

/** 文件的格式，例如 `flac`。认不出来的是空的 */
export const formatOf = (path: string): string => /\.([a-z0-9]{1,5})$/i.exec(path)?.[1].toLowerCase() ?? ''

/** 名字里有 `query` 的，最近下载的在前 */
export function pickDownloads<T extends DownloadFacts>(downloads: readonly T[], query: string): T[] {
  const wanted = query.trim().toLowerCase()
  const matches = ({ title, artist, album }: T) => !wanted || [title, artist, album].some(text => text.toLowerCase().includes(wanted))
  return downloads.filter(matches).sort((left, right) => right.downloadedAt - left.downloadedAt)
}
