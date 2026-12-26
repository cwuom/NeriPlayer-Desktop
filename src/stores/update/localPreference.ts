// 应用更新的偏好只属于这台电脑：不进设置备份、不跨设备同步，所以放 localStorage

export function readPreference(key: string): string | null {
  try {
    return localStorage.getItem(key)
  } catch {
    return null
  }
}

export function writePreference(key: string, value: string | null) {
  try {
    if (value === null) localStorage.removeItem(key)
    else localStorage.setItem(key, value)
  } catch {
    // 隐私模式或存储被禁用时偏好只在本次运行内生效
  }
}
