// 记住模组把哪些歌改成了什么样，同一首歌再次播放时不用再问。回答的模组变了就要换一个新的
import type { TrackInfo } from '@/types/track'
import { labelsOf, originalOf, relabeled, sameLabels, type Labels } from './labels'

const MAX_KNOWN = 300

export type Relabel = (track: TrackInfo) => TrackInfo

/** 同一首歌在队列里和正在播放处各有一份，只算一次，两处就一定一样 */
function oncePerLook(change: (track: TrackInfo) => TrackInfo): Relabel {
  const seen = new Map<string, Labels | null>()
  return (track) => {
    const key = JSON.stringify([track.id, labelsOf(track)])
    if (!seen.has(key)) {
      const next = change(track)
      seen.set(key, next === track ? null : labelsOf(next))
    }
    const labels = seen.get(key)
    return labels ? { ...track, ...labels } : track
  }
}

export class SongCorrections {
  private readonly known = new Map<string, { asked: Labels, wanted: Labels }>()
  /** 这里改过的歌，`from` 是改之前显示的样子，可能是模组在列表里改的。`own` 是当时歌自己的 */
  private readonly changed = new Map<string, { from: Labels, to: Labels, own: Labels }>()

  /** `ask` 拿原来的歌去问，`apply` 把播放器里的歌都换一遍样子 */
  constructor(private readonly ask: (song: TrackInfo) => Promise<TrackInfo>, private readonly apply: (change: Relabel) => void) {}

  private async wantedFor(original: TrackInfo): Promise<Labels> {
    const known = this.known.get(original.id)
    // 用户改过这首歌的信息就重新问
    if (known && sameLabels(known.asked, original)) return known.wanted
    const wanted = labelsOf(await this.ask(original))
    this.known.set(original.id, { asked: labelsOf(original), wanted })
    if (this.known.size > MAX_KNOWN) this.known.delete(this.known.keys().next().value as string)
    return wanted
  }

  /** `still` 说问完以后还要不要改 */
  async correct(song: TrackInfo, still: () => boolean): Promise<void> {
    const original = originalOf(song)
    const wanted = await this.wantedFor(original)
    // 没有要改的就不动，它现在的名字可能是另一个模组在列表里改的
    if (!still() || sameLabels(wanted, original) || sameLabels(wanted, song)) return
    const earlier = this.changed.get(song.id)
    this.changed.set(song.id, { from: earlier && sameLabels(song, earlier.to) ? earlier.from : labelsOf(song), to: wanted, own: labelsOf(original) })
    this.apply(oncePerLook(track => (track.id === song.id && sameLabels(track, song) ? relabeled(track, wanted) : track)))
  }

  /** 改回原来显示的样子。这里没有改过的不动 */
  private before(song: TrackInfo): TrackInfo {
    const change = this.changed.get(song.id)
    if (!change || sameLabels(song, change.from)) return song
    const own = labelsOf(originalOf(song))
    // 改过以后用户又编辑了这首歌，就用歌自己的，哪怕写得和模组改的一样
    return relabeled(song, sameLabels(song, change.to) && sameLabels(own, change.own) ? change.from : own)
  }

  restore(): void {
    if (this.changed.size) this.apply(oncePerLook(track => this.before(track)))
    this.changed.clear()
  }
}
