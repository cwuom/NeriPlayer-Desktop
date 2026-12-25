// 模组放在应用自己页面里的东西：顶栏按钮、卡片、标签和首页
import { defineStore } from 'pinia'
import type { ModIcon, ModPageTarget } from '@/modules/mods/types'

/** 探索页、媒体库里直接显示一个模组页面的标签 */
export interface ModTab {
  /** `mod:<模组编号>:<标签编号>`，可以存进设置 */
  key: string
  modId: string
  title: string
  icon: ModIcon | null
  page: ModPageTarget
  /** 替换掉这个模组音源自己的标签 */
  source: boolean
}

export const useModPlacesStore = defineStore('modPlaces', () => {
  const tabs = (_place: 'library' | 'explore'): ModTab[] => []
  return { tabs }
})
