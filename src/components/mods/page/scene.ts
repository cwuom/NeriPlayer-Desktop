// 一页里的内容块共用的：点了以后交给谁、歌曲的菜单、这一块有多宽
import { inject, onBeforeUnmount, onMounted, provide, ref, shallowRef, type InjectionKey, type Ref, type ShallowRef } from 'vue'
import type { PageAction } from '@/modules/mods/page/model'
import { askToOpen } from '@/stores/mods/screen/dialogs'
import { tellPressFailure, type OpenedModPage } from '@/stores/mods/screen/pages'
import type { TrackInfo } from '@/types/track'

interface SongMenu { event: MouseEvent, track: TrackInfo, play: () => void }

export interface PageScene {
  page: OpenedModPage
  /** 打开以前会先给用户看完整的网址 */
  openLink: (url: string) => void
  /** 右键点了哪一首，菜单由 ModPageBody 画 */
  songMenu: ShallowRef<SongMenu | null>
}

const PAGE_SCENE: InjectionKey<PageScene> = Symbol('mod-page')

/** 画这一页的组件先调用它，里面的内容块才知道点了交给谁 */
export function providePage(page: OpenedModPage): void {
  const left = new AbortController()
  const { modId } = page
  provide(PAGE_SCENE, {
    page,
    openLink: url => {
      askToOpen(url, { modId, modName: page.mod?.manifest.name ?? modId, signal: left.signal }).catch(error => tellPressFailure(modId, error))
    },
    songMenu: shallowRef(null),
  })
  // 离开这一页时，问到一半的窗口也收走
  onBeforeUnmount(() => left.abort())
}

export function usePageScene(): PageScene & { isRunning: (action: PageAction | null) => boolean } {
  const scene = inject(PAGE_SCENE)
  if (!scene) throw new Error('page blocks need a mod page around them')
  return { ...scene, isRunning: action => action?.run != null && scene.page.state.value.running.has(action.run) }
}

/** 按自己的宽度排版的几种块用它，窗口、侧栏和弹窗里都一样 */
export function useWidth(element: Ref<HTMLElement | null>): Ref<number> {
  const width = ref(0)
  let observer: ResizeObserver | null = null
  onMounted(() => {
    if (!element.value) return
    width.value = element.value.clientWidth
    observer = new ResizeObserver(entries => { width.value = entries[entries.length - 1].contentRect.width })
    observer.observe(element.value)
  })
  onBeforeUnmount(() => observer?.disconnect())
  return width
}
