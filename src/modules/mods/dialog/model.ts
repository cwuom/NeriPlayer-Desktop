// 模组弹出的对话框，由应用来画。写着是谁弹的，关闭按钮始终都在
import type { ModIcon, ModPageTarget, ModSetting } from '../types'

/** `own` 是模组自己的图标 */
export type ModDialogIcon = 'own' | ModIcon

/** 列表里的一行，点了以后把 `answer` 原样交给模组。`heading` 是分组的小标题，点不了 */
export interface ModDialogItem { title: string, detail: string, answer: unknown, icon: ModIcon | null, heading: boolean }

/** 从 `options` 里挑，挑的数量要在 `min` 和 `max` 之间才能确认。`picked` 是一打开就选中的那几行 */
export interface ModDialogChoice {
  kind: 'choice'
  key: string
  title: string
  description: string
  options: ModDialogItem[]
  multiple: boolean
  min: number
  max: number
  picked: number[]
}

export type ModDialogField =
  | { kind: 'control', setting: ModSetting }
  | { kind: 'heading', title: string }
  | ModDialogChoice

/** `wide` 是横幅，否则是方形 */
export interface ModDialogImage { url: string, wide: boolean, description: string }
export interface ModDialogButton { title: string, answer: unknown, danger: boolean }

/** 有 `items` 时点一项就算回答，有 `fields` 时是表单，`page` 不为空时中间画的是那一页的内容 */
export interface ModDialog {
  title: string
  message: string
  items: ModDialogItem[]
  fields: ModDialogField[]
  confirm: string
  cancel: string
  sheet: boolean
  icon: ModDialogIcon | null
  image: ModDialogImage | null
  buttons: ModDialogButton[]
  page: ModPageTarget | null
}

/** 从 0 到 1，不知道还要多久时是空 */
export interface ModProgressStep { value: number | null, message: string }
export interface ModProgress { title: string, icon: ModDialogIcon | null, cancel: string, first: ModProgressStep }

export type ModTone = 'normal' | 'success' | 'warning' | 'error'
export interface ModSnackbar { text: string, icon: ModIcon | null, action: string | null, millis: number, tone: ModTone }
export type ModSnackbarEnd = 'action' | 'dismissed' | 'timeout'
