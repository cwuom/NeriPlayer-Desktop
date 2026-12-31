// 整行、整张卡片可点的 div 用键盘操作：模板里写 role="button" tabindex="0" data-press，
// 焦点在它上面时 Enter 和空格等于点一下。全页共用一组监听，长列表不用每行各挂一个；
// 捕获阶段认领按键，空格因此不会滚动页面，也轮不到播放/暂停快捷键和弹窗的回车确认。
// 行里还有按钮时写在行内的文字块上，点击冒泡到整行：role="button" 里面的内容读屏软件看不到，
// 写在行上会把那些按钮藏起来

const isRow = (target: EventTarget | null): target is HTMLElement =>
  target instanceof HTMLElement && target.hasAttribute('data-press')

export function installRowKeys(target: Window = window): () => void {
  let pressingMouse = false

  const onKeydown = (event: KeyboardEvent) => {
    if ((event.key !== 'Enter' && event.key !== ' ') || event.defaultPrevented || !isRow(event.target)) return
    if (event.ctrlKey || event.metaKey || event.altKey) return
    event.preventDefault()
    // 连发不算：按住回车不能把同一首歌反复从头播
    if (!event.repeat) event.target.click()
  }

  // 用鼠标点行不留焦点，和行还不能聚焦时一样：点歌之后按空格是暂停，不是把这首歌再播一遍。
  // 浏览器在 mousedown 派发完之后同步移动焦点，下一个任务里就不再是鼠标引起的了
  const onMousedown = () => {
    pressingMouse = true
    setTimeout(() => { pressingMouse = false })
  }
  const onFocus = (event: FocusEvent) => {
    if (pressingMouse && isRow(event.target)) event.target.blur()
  }

  target.addEventListener('keydown', onKeydown, true)
  target.addEventListener('mousedown', onMousedown, true)
  target.addEventListener('focus', onFocus, true)
  return () => {
    target.removeEventListener('keydown', onKeydown, true)
    target.removeEventListener('mousedown', onMousedown, true)
    target.removeEventListener('focus', onFocus, true)
  }
}
