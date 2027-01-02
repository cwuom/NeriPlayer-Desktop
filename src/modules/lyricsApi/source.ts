// 本地歌词接口里的歌词来源标识和名称。名称给其他软件直接显示，不随界面语言变化
import { normalizeLyricSource } from '@/modules/lyrics/lyricOffset'

const SOURCE_NAMES = new Map(Object.entries({
  netease: 'NetEase Cloud Music',
  qq: 'QQ Music',
  kugou: 'Kugou Music',
  lrclib: 'LRCLIB',
  amll_ttml: 'AMLL TTML DB',
  bilibili_cc: 'Bilibili CC',
  youtube: 'YouTube Music',
  subsonic: 'Music server',
  local: 'Local file',
  localedit: 'Edited',
  mod: 'Mod',
}))

/** 来源未知时两项都为空 */
export function describeLyricSource(raw: string | null): { source: string, sourceName: string } {
  const known = normalizeLyricSource(raw)
  const source = known && known !== 'none' ? known : (raw ?? '').toLowerCase().replace(/[^a-z0-9]/g, '')
  const sourceName = SOURCE_NAMES.get(source)
  return sourceName ? { source, sourceName } : { source: '', sourceName: '' }
}
