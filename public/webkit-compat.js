// macOS 10.15 自带的 WebKit 缺几个接口，缺了播放页、歌词和横向列表会直接报错；引擎自带的一律不动。
// 要赶在主脚本之前装好（歌词核心加载时就继承 EventTarget），不经过构建，只能用 Safari 13 认识的写法
(function () {
  // Safari 14 之前不能 new EventTarget()，歌词播放器继承它；DOM 节点是现成的事件目标，转交给它
  function canConstruct() {
    try {
      return !!new EventTarget()
    } catch {
      return false
    }
  }
  if (!canConstruct()) {
    var ListenerTarget = function () {
      Object.defineProperty(this, '_listeners', { value: document.createDocumentFragment() })
    }
    ;['addEventListener', 'removeEventListener', 'dispatchEvent'].forEach(function (method) {
      ListenerTarget.prototype[method] = function () {
        return this._listeners[method].apply(this._listeners, arguments)
      }
    })
    window.EventTarget = ListenerTarget
  }

  // Safari 14
  if (!Blob.prototype.arrayBuffer) {
    Blob.prototype.arrayBuffer = function () {
      return new Response(this).arrayBuffer()
    }
  }

  // Safari 13.1：没有时只报一次初始尺寸，之后跟着窗口大小走。
  // 每行歌词都会登记一次，同一帧登记的合在一起报，已经报过的不再重新量
  if (!window.ResizeObserver) {
    window.ResizeObserver = function (callback) {
      var elements = []
      var added = []
      var report = targets => {
        if (!targets.length) return
        callback(targets.map(element => ({ target: element, contentRect: element.getBoundingClientRect() })), this)
      }
      var reportAll = () => report(elements)
      var reportAdded = () => {
        var targets = added
        added = []
        report(targets)
      }
      this.observe = function (element) {
        if (!elements.length) window.addEventListener('resize', reportAll)
        if (elements.indexOf(element) < 0) elements.push(element)
        if (!added.length) requestAnimationFrame(reportAdded)
        if (added.indexOf(element) < 0) added.push(element)
      }
      this.unobserve = function (element) {
        elements = elements.filter(item => item !== element)
        added = added.filter(item => item !== element)
        if (!elements.length) window.removeEventListener('resize', reportAll)
      }
      this.disconnect = function () {
        elements = []
        added = []
        window.removeEventListener('resize', reportAll)
      }
    }
  }

  // Safari 13.1：没有动画时当作立刻播完，等它收尾的页面切换才能继续
  if (!Element.prototype.animate) {
    Element.prototype.animate = function () {
      var animation = { currentTime: 0, playbackRate: 1, playState: 'finished', effect: null, onfinish: null }
      ;['play', 'pause', 'cancel', 'finish', 'reverse', 'updatePlaybackRate', 'addEventListener', 'removeEventListener']
        .forEach(function (method) { animation[method] = function () {} })
      animation.finished = Promise.resolve(animation)
      animation.finished.then(function () { if (animation.onfinish) animation.onfinish() })
      return animation
    }
  }
}())
