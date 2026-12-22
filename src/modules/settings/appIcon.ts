// 应用图标预设，名字与手机端一致；`src-tauri/src/app_icon.rs` 里的名单要和这里一样。
// 程序坞、任务栏与托盘由后端在保存设置时更换，这里只管设置页和应用内显示的标志
export const APP_ICONS = [
  'classic', 'sakura', 'minimal', 'wave', 'ribbon', 'gold', 'vinyl', 'cassette', 'ink',
] as const

export type AppIcon = (typeof APP_ICONS)[number]

export const DEFAULT_APP_ICON: AppIcon = 'classic'

export function normalizeAppIcon(value: unknown): AppIcon {
  return APP_ICONS.find(icon => icon === value) ?? DEFAULT_APP_ICON
}

export function appIconUrl(icon: AppIcon): string {
  return icon === DEFAULT_APP_ICON ? '/app-icon.png' : `/app-icons/${icon}.svg`
}
