// 主窗口默认隐藏，等界面挂载完才显示。挂载中途抛错时窗口会一直藏着，用户只会觉得「双击没反应」，
// 所以无论成败都要显示窗口，失败时留下看得见、能截图反馈的错误说明

export interface MainWindowBoot {
  mount: () => Promise<void>
  show: () => Promise<void>
  onFailure: (error: unknown) => void | Promise<void>
  /**
   * 页面已经画出来（正常界面或错误说明）：告诉后端这次启动成功。后端据此判断上次启动有没有卡在
   * WebView 里，接连卡住会改用兼容渲染。挂载出错不算渲染故障，同样要报，但要说明界面没挂上：
   * 这样的页面接不了手，托盘里的播放仍由后端管着
   */
  ready?: (mounted: boolean) => Promise<void>
  /**
   * 界面正常挂上后询问这次要不要留在托盘（开机自启的静默启动）。挂载出错时不问，照常显示错误说明；
   * 问不到按要显示处理
   */
  stayInTray?: () => Promise<boolean>
}

export async function bootMainWindow({ mount, show, onFailure, ready, stayInTray }: MainWindowBoot): Promise<void> {
  let mounted = false
  try {
    await mount()
    mounted = true
  } catch (error) {
    try {
      await onFailure(error)
    } catch {
      // 兜底界面自己出错也不能挡住下面显示窗口
    }
  }
  const hidden = mounted && stayInTray ? await stayInTray().catch(() => false) : false
  if (!hidden) await show().catch(() => {})
  await ready?.(mounted).catch(() => {})
}

export function describeBootError(error: unknown): string {
  if (error instanceof Error) {
    const summary = `${error.name}: ${error.message}`
    return error.stack?.includes(error.message) ? error.stack : `${summary}\n${error.stack ?? ''}`.trimEnd()
  }
  return String(error)
}

/**
 * 在挂载点里放一段错误说明；Vue 已经挂上时（挂载之后的步骤才出错）保留现有界面，返回 false。
 * 此时 i18n 与全局样式可能都没加载，文案中英并列，颜色沿用 theme-init.js 设在根元素上的前景色
 */
export function renderBootFailure(root: HTMLElement, error: unknown): boolean {
  if (root.hasAttribute('data-v-app')) return false
  const doc = root.ownerDocument
  const panel = doc.createElement('main')
  panel.setAttribute('role', 'alert')
  panel.style.cssText = 'box-sizing:border-box;height:100vh;padding:48px;display:flex;flex-direction:column;'
    + 'gap:16px;justify-content:center;font-family:MiSans,Inter,sans-serif;color:inherit;'

  const title = doc.createElement('h1')
  title.style.cssText = 'margin:0;font-size:20px;font-weight:600;'
  title.textContent = 'NeriPlayer 界面加载失败 / NeriPlayer could not load its interface'

  const hint = doc.createElement('p')
  hint.style.cssText = 'margin:0;font-size:14px;line-height:1.6;opacity:.8;'
  hint.textContent = '请重新加载或重启应用；问题持续时请到 GitHub Issues 反馈并附上下面的信息。'
    + ' Reload or restart the app; if it keeps happening, report it on GitHub Issues with the details below.'

  const details = doc.createElement('pre')
  details.style.cssText = 'margin:0;max-height:40vh;overflow:auto;padding:12px;border-radius:8px;font-size:12px;'
    + 'white-space:pre-wrap;word-break:break-all;user-select:text;background:rgba(127,127,127,.12);'
  details.textContent = describeBootError(error)

  const reload = doc.createElement('button')
  reload.type = 'button'
  reload.style.cssText = 'align-self:flex-start;padding:8px 20px;border-radius:999px;border:1px solid currentColor;'
    + 'background:transparent;color:inherit;font:inherit;font-size:14px;cursor:pointer;'
  reload.textContent = '重新加载 / Reload'
  reload.addEventListener('click', () => doc.defaultView?.location.reload())

  panel.append(title, hint, details, reload)
  root.textContent = ''
  root.append(panel)
  return true
}
