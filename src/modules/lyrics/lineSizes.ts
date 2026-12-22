export type LineSize = [width: number, height: number]

/**
 * 每行歌词的显示尺寸，只记真实量到的。
 *
 * AMLL 判断一行是否进入画面时要用行高，没有记录（或记的是 0）就当场去读一次 clientHeight。
 * 逐字动画刚改过样式，这一读会逼着整页重算样式，几十行每帧都读就占掉播放页近一半的渲染时间。
 * 还没挂进页面的行，尺寸通知报的是 0×0，不能让它盖掉预先填好的估算值
 */
export class LineSizes<Line extends WeakKey> extends WeakMap<Line, LineSize> {
  override set(line: Line, size: LineSize): this {
    return size[1] > 0 ? super.set(line, size) : this
  }

  /** 还没量过的行先按 AMLL 排版时的缺省行高（容器高度的 1/5）算，挂载后换成真实高度 */
  estimate(lines: Iterable<Line>, [width, height]: LineSize): void {
    for (const line of lines) {
      if (!this.has(line)) this.set(line, [width, height / 5])
    }
  }
}
