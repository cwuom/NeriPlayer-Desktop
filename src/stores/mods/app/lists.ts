// 让模组整理应用里的列表：搜索结果、歌单和首页推荐，还有分享出去的文字
// 只能挑选、排序和改显示的名字，不能塞进别的东西。没有模组订阅或者没改时，返回的就是传进来的那个
import { computed, shallowRef, watch, type ComputedRef, type Ref } from 'vue'
import { editedText, listIn, MAX_QUERY, MAX_SHARE, rearranged, wordsOf, type Listed } from '@/modules/mods/app/answers'
import { relabeled } from '@/modules/mods/app/labels'
import { foldHook, hasHook } from '@/modules/mods/hooks'
import { normalizeTrack } from '@/modules/playback/trackModel'
import type { Fields } from '@/modules/mods/read'
import type { TrackInfo } from '@/types/track'
import { digest } from '@/modules/mods/digest'
import { shareSong } from '../songs'
import { answeringOf, rounds } from './follow'

/** 真正拿去搜索的文字，界面上仍然是用户输入的那一句 */
export const searchedText = (source: string, query: string): Promise<string> =>
  foldHook('search.query', query, (_, current, answer) => wordsOf(answer, 'query', MAX_QUERY) ?? current, current => ({ source, query: current }))

function arrange<T>(
  hook: string, place: object, items: readonly T[], describe: (item: T) => Listed, edit?: (item: T, answer: Fields) => T,
): Promise<readonly T[]> {
  if (!items.length || !hasHook(hook)) return Promise.resolve(items)
  return foldHook(hook, items, (_, current, answer) => {
    // 应用自己的列表从来不是空的，回答不是列表就当没有改
    if (!listIn(answer, 'items')) return current
    return rearranged(current, current.map(describe), answer, edit)
  }, current => ({ ...place, items: current.map(describe) }))
}

/** 整理列表的权限只管挑选、排序和显示的名字，换封面要用 `cover.load` */
function renamed(track: TrackInfo, answer: Fields): TrackInfo {
  const title = editedText(answer.title, track.title)
  const artist = editedText(answer.artist, track.artist)
  return title || artist ? relabeled(track, { ...(title ? { title } : {}), ...(artist ? { artist } : {}) }) : track
}

/** 搜出来的歌。`T` 是搜索页自己的格式 */
export const searchedSongs = <T extends { id: string, title: string, artist: string }>(
  source: string, query: string, songs: readonly T[],
): Promise<readonly T[]> => arrange('search.results', { source, query }, songs, song => shareSong(normalizeTrack(song)), (song, answer) => {
  const track = normalizeTrack(song)
  const { title, artist } = renamed(track, answer)
  return title === track.title && artist === track.artist ? song : { ...song, title, artist }
})

/** 打开的歌单。`source` 和模组看到的歌曲来源同样的写法，本地歌单是 `local`，模组的歌单是模组的编号 */
export interface ShownPlaylist { source: string, id: string, title: string }

/** 服务器的标识里带着是哪台服务器，和歌曲一样只给摘要 */
const publicId = ({ source, id }: ShownPlaylist): string => (source === 'server' ? digest(id) : id)

/** 本地歌单只能挑选和排序。改过名字的歌再被编辑或收藏，就会写进用户自己的歌单里 */
export const modPlaylistItems = (playlist: ShownPlaylist, tracks: readonly TrackInfo[]): Promise<readonly TrackInfo[]> => arrange(
  'playlist.load', { ...playlist, id: publicId(playlist) }, tracks, shareSong, playlist.source === 'local' ? undefined : renamed,
)

/** 首页的一组歌曲 */
export const modRecommendedSongs = (source: string, section: string, songs: readonly TrackInfo[]): Promise<readonly TrackInfo[]> =>
  arrange('recommend.results', { source, section, type: 'songs' }, songs, shareSong, renamed)

export interface ModCard extends Listed { title: string, subtitle: string }

/** 首页的一组歌单、专辑或视频，只能挑选和排序。`describe` 给的编号在同一组里不能重复 */
export const modRecommendedCards = <T>(source: string, section: string, cards: readonly T[], describe: (card: T) => ModCard): Promise<readonly T[]> =>
  arrange('recommend.results', { source, section, type: 'playlists' }, cards, describe)

/**
 * 页面里用的：先照原样显示，模组答了再换上。歌单内容变了而模组还没重新答完时，仍显示上一次排好的，不来回闪。
 * 要在组件的 setup 里调用
 */
export function useArranged<T>(
  hook: 'playlist.load' | 'recommend.results', items: () => readonly T[], ask: (items: readonly T[]) => Promise<readonly T[]>,
  group: () => string = () => '',
): Ref<readonly T[]> {
  const shown = shallowRef(items())
  /** 现在显示的是哪一份歌单排好的样子，照原样显示时是 null */
  let arranged: string | null = null
  const begin = rounds()
  watch([items, () => answeringOf(hook), group], async ([now, mods, key]) => {
    const still = begin()
    const asks = !!mods && now.length > 0
    if (!asks || arranged !== key) {
      shown.value = now
      arranged = null
    }
    if (!asks) return
    const answer = await ask(now)
    if (!still()) return
    shown.value = answer
    arranged = key
  }, { immediate: true, flush: 'sync' })
  return shown
}

/** 打开的歌单可以由模组挑选和排序。没有模组要整理时，显示的就是原来那一份 */
export function useShownPlaylist(playlist: () => ShownPlaylist, tracks: () => TrackInfo[]): ComputedRef<TrackInfo[]> {
  const arranged = useArranged('playlist.load', tracks, songs => modPlaylistItems(playlist(), songs), () => `${playlist().source}|${playlist().id}`)
  return computed(() => arranged.value as TrackInfo[])
}

/** 现在有没有模组要整理歌单。它排过的顺序不是歌单自己的顺序，这时不能再拖动排序 */
export const modsArrangePlaylists = (): boolean => hasHook('playlist.load')

/** 分享出去的文字。`url` 是歌曲的链接，没有时是 null */
export const modShareText = (track: TrackInfo, text: string, url: string | null): Promise<string> =>
  foldHook('share.text', text, (_, current, answer) => wordsOf(answer, 'text', MAX_SHARE) ?? current,
    current => ({ song: shareSong(track), text: current, url: url || null }))
