// 平台相关的快捷键适配
//
// macOS 用 Command，Windows / Linux 用 Ctrl。三端统一走 primaryModifier()
// 判断，避免各处散落 metaKey/ctrlKey 分支。

import { detectPlatform } from '@/utils/platform'

export const isMacPlatform = detectPlatform() === 'mac'
export const isWindowsPlatform = detectPlatform() === 'windows'
export const isLinuxPlatform = detectPlatform() === 'linux'

/// 全局鼠标钩子只在 Windows 上存在：其它平台没有原生鼠标钩子，
/// 全局鼠标键只是应用内生效，此时不能因为存在全局绑定就跳过应用内动作。
export const hasNativeMouseHook = isWindowsPlatform

/// 主修饰键是否按下：macOS 为 ⌘，其余为 Ctrl
export function hasPrimaryModifier(event: KeyboardEvent): boolean {
  return isMacPlatform ? event.metaKey : event.ctrlKey
}

/// 除主修饰键外没有别的修饰键，避免和系统/浏览器快捷键抢
export function hasOnlyPrimaryModifier(event: KeyboardEvent): boolean {
  if (!hasPrimaryModifier(event)) return false
  if (event.altKey) return false
  return isMacPlatform ? !event.ctrlKey : !event.metaKey
}

export function hasNoModifier(event: KeyboardEvent): boolean {
  return !event.metaKey && !event.ctrlKey && !event.altKey
}

/// 展示用的修饰键符号
export const primaryModifierLabel = isMacPlatform ? '⌘' : 'Ctrl'

/// 焦点是否落在可输入元素上，是则让位给输入
export function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable) return true
  const tag = target.tagName
  if (tag === 'TEXTAREA' || tag === 'SELECT') return true
  if (tag !== 'INPUT') return false
  const type = (target as HTMLInputElement).type
  // range 原生依赖方向键调值，必须视为可输入目标，否则全局方向键快捷键会劫持所有
  // 滑条（设置页音量/淡入淡出/模糊等 12+ 个滑条无法键盘调节，UI-003）
  return !['checkbox', 'radio', 'button', 'submit', 'reset', 'color'].includes(type)
}

const SLIDER_KEYS = new Set(['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'PageUp', 'PageDown'])

/// 这次按键是否该留给焦点所在的控件。滑条只用方向键一类的键调值，
/// 拖过它之后焦点会留在上面，空格暂停、M 静音这些快捷键不能因此失灵
export function ownsKey(target: EventTarget | null, key: string): boolean {
  if (!isEditableTarget(target)) return false
  if (target instanceof HTMLInputElement && target.type === 'range') return SLIDER_KEYS.has(key)
  return true
}
