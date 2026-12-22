/**
 * 让动画停在起点，等下一帧画出来再走。播放页一进一出，这一帧要排版、绘制整页内容，
 * 动画的时间却照常在走：等画面终于出来，位置已经在半路，看上去就是先顿一下再跳过去。
 * 画完再起步，看到的第一帧就是起点，之后由合成器接着放，不受主线程影响
 */
export function playOncePainted(...animations: Animation[]): void {
  animations.forEach(animation => animation.pause())
  requestAnimationFrame(() => setTimeout(() => {
    // 等的时候已经被取消或改道的不能再放，play 会让它从头开始
    animations.filter(animation => animation.playState === 'paused').forEach(animation => animation.play())
  }))
}
