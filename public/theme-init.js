(function () {
  var mode = 'system'
  try {
    mode = localStorage.getItem('theme-mode') || mode
  } catch (error) {
    // 存储被禁用时先按系统主题显示，后面的兜底还要接着装上
    console.error(error)
  }
  var isDark = mode === 'dark' || (
    mode === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches
  )
  var background = isDark ? 'rgb(16,16,20)' : 'rgb(242,242,247)'
  var foreground = isDark ? 'rgb(241,241,245)' : 'rgb(30,30,33)'
  document.documentElement.style.background = background
  document.documentElement.style.color = foreground
  document.documentElement.className = isDark ? 'dark-theme' : 'light-theme'
}())

// 主脚本加载到一半就抛错（系统自带的浏览器引擎太旧、某个模块初始化失败）时，main.ts 里的兜底还没装上，
// 窗口会藏着，十几秒后显示出来也是一片空白。这里不经过构建，只能用旧引擎也认识的写法
;(function () {
  if (/[?&]window=/.test(location.search)) return

  function call(command, args) {
    try {
      var result = window.__TAURI_INTERNALS__.invoke(command, args)
      if (result && result.catch) result.catch(function () {})
    } catch (error) {
      // 后端超时后也会把窗口显示出来
      console.error(error)
    }
  }

  window.addEventListener('error', function (event) {
    var root = document.getElementById('app')
    // main.ts 跑起来以后由它自己处理；资源加载失败没有 message
    if (!root || !event.message || document.documentElement.hasAttribute('data-boot')) return
    document.documentElement.setAttribute('data-boot', 'failed')

    var panel = document.createElement('main')
    panel.setAttribute('role', 'alert')
    panel.style.cssText = 'box-sizing:border-box;height:100vh;padding:48px;font-family:MiSans,Inter,sans-serif;overflow:auto;'
    var title = document.createElement('h1')
    title.style.cssText = 'margin:0 0 16px;font-size:20px;font-weight:600;'
    title.textContent = 'NeriPlayer 界面加载失败 / NeriPlayer could not load its interface'
    var hint = document.createElement('p')
    hint.style.cssText = 'margin:0 0 16px;font-size:14px;line-height:1.6;'
    hint.textContent = '请更新系统或 NeriPlayer 后重试；问题持续时请到 GitHub Issues 反馈并附上下面的信息。'
      + ' Update your system or NeriPlayer and try again; if it keeps happening, report it on GitHub Issues with the details below.'
    var details = document.createElement('pre')
    details.style.cssText = 'margin:0;font-size:12px;white-space:pre-wrap;word-break:break-all;user-select:text;-webkit-user-select:text;'
    details.textContent = (event.error && event.error.stack ? event.message + '\n' + event.error.stack : event.message)
      + '\n' + (event.filename || '') + ':' + event.lineno + ':' + event.colno + '\n' + navigator.userAgent
    panel.appendChild(title)
    panel.appendChild(hint)
    panel.appendChild(details)
    root.textContent = ''
    root.appendChild(panel)

    call('plugin:window|show', { label: 'main' })
    // 已经有东西可看，不算渲染故障，别让下次启动改用兼容渲染
    call('startup_ready', { failed: true })
  })
}())
