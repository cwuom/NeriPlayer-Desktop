import { NETEASE_HOME_SECTIONS } from '@/modules/library/neteaseHome'

/** 首页栏目名的文案键；编辑器和首页标题用同一份名字 */
const TITLE_KEYS: Record<string, string> = {
  ...Object.fromEntries(NETEASE_HOME_SECTIONS.map(section => [section.key, section.titleKey])),
  private_fm: 'roaming.title',
  continue: 'home.continue_play',
  bili_music_rank: 'home.bili_music_rank',
  bili_music_hot: 'home.bili_music_hot',
  youtube_guess: 'home.youtube_guess',
  youtube_daily: 'home.youtube_daily',
  recent: 'home.recent_play',
  local_music: 'home.local_music',
  bili_favorites: 'library.bilibili_favorites',
  my_playlists: 'home.my_playlists',
}

export function homeSectionTitleKey(id: string): string {
  return TITLE_KEYS[id] ?? `home.layout.names.${id}`
}
