// 打开着的页面，按编号找。脚本送来新内容时只说编号，要认准是同一个模组的
import { ModFailure } from '../failure'
import { numberOf, type Fields } from '../read'
import type { ModPageTarget } from '../types'
import type { PageFrames } from './frames'
import { ModPageView, type PageHost } from './view'

interface OpenPage { modId: string, view: ModPageView }

const open = new Map<number, OpenPage>()
// 界面重新载入以后脚本还在，从时间数起才不会碰上它手里的旧编号
let next = Date.now()

export function openPageView(modId: string, target: ModPageTarget, title: string, host: PageHost, frames: PageFrames | null = null): ModPageView {
  const number = next++
  const view = new ModPageView(number, target, title, host, frames)
  open.set(number, { modId, view })
  return view
}

export function closePageView(view: ModPageView): void {
  open.delete(view.number)
  view.close()
}

/** 已经关掉的页面脚本还可能再送一次，当作没这回事 */
export function pageViewOf(modId: string, input: Fields): ModPageView | null {
  const page = open.get(numberOf(input.view) ?? -1)
  if (page && page.modId !== modId) throw new ModFailure('this page belongs to another mod')
  return page?.view ?? null
}

/** 看得见的页面是谁的，它们的脚本不能因为闲置被关掉 */
export const shownPageOwners = (): string[] => [...open.values()].filter(({ view }) => view.isShown).map(({ modId }) => modId)
