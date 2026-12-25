// 让模组整理首页的推荐。先照原样显示，模组答了再换上。内容没换的那几组不重复问
import { computed, shallowRef, watch, type ComputedRef } from 'vue'
import type { TrackInfo } from '@/types/track'
import { answeringOf } from './follow'
import { modRecommendedCards, modRecommendedSongs } from './lists'

const HOOK = 'recommend.results'

export interface HomeCard { key: string, name: string, meta: string }
/** 首页上的一组，里面是歌曲或者卡片。`source` 是哪个平台，为空的不是推荐，不给模组看 */
export interface HomeGroup<Card extends HomeCard = HomeCard> {
  id: string
  source: 'netease' | 'bilibili' | 'youtube' | ''
  section: string
  songs: readonly TrackInfo[]
  cards: readonly Card[]
}
type Shown<Card extends HomeCard> = Pick<HomeGroup<Card>, 'songs' | 'cards'>

const bareId = (key: string): string => key.slice(key.indexOf(':') + 1)
const signatureOf = (mods: string, { id, songs, cards }: HomeGroup): string =>
  [mods, id, ...songs.map(song => song.id), ...cards.map(card => card.key)].join('\n')

/** 手机上只有网易云的歌曲会以歌曲的样子给模组，其他平台的都是卡片 */
async function ask<Card extends HomeCard>({ source, section, songs, cards }: HomeGroup<Card>): Promise<Shown<Card>> {
  return {
    songs: source === 'netease' ? await modRecommendedSongs(source, section, songs)
      : await modRecommendedCards(source, section, songs, ({ id, title, artist }) => ({ id: bareId(id), title, subtitle: artist })),
    cards: await modRecommendedCards(source, section, cards, ({ key, name, meta }) => ({ id: bareId(key), title: name, subtitle: meta })),
  }
}

export function useArrangedHome<Card extends HomeCard>(groups: () => readonly HomeGroup<Card>[]): ComputedRef<(group: HomeGroup<Card>) => Shown<Card>> {
  const answers = shallowRef<ReadonlyMap<string, Shown<Card>>>(new Map())
  const mods = computed(() => answeringOf(HOOK))
  const wanted = computed(() => (mods.value ? groups().filter(({ source, songs, cards }) => source && (songs.length || cards.length)) : []))
  let turn: Promise<unknown> = Promise.resolve()

  async function answer(group: HomeGroup<Card>, signature: string): Promise<void> {
    const isShown = () => wanted.value.some(one => signatureOf(mods.value, one) === signature)
    if (answers.value.has(signature) || !isShown()) return
    const arranged = await ask(group)
    if (isShown()) answers.value = new Map([...answers.value, [signature, arranged]])
  }

  watch([wanted, mods], ([shown, by]) => {
    const signatures = shown.map(group => signatureOf(by, group))
    const kept = new Map([...answers.value].filter(([signature]) => signatures.includes(signature)))
    if (kept.size !== answers.value.size) answers.value = kept
    shown.forEach((group, index) => { turn = turn.then(() => answer(group, signatures[index])) })
  }, { immediate: true })

  return computed(() => {
    const [by, known] = [mods.value, answers.value]
    return group => (known.size && known.get(signatureOf(by, group))) || group
  })
}
