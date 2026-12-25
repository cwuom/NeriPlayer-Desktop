// 交给着色器的封面。换歌时在旧的上面慢慢盖上新的，不会突然换掉
const SIZE = 512
const FADE_SECONDS = 0.3

/** 取中间最大的正方形，和页面上的封面一样 */
/** 没写大小的矢量图会报 0 */
const sideOf = (pixels: number): number => pixels || SIZE

export function centeredSquare(width: number, height: number): [x: number, y: number, side: number] {
  const side = Math.min(width, height)
  return [(width - side) / 2, (height - side) / 2, side]
}

export class CoverPicture {
  private readonly front = CoverPicture.board()
  private readonly behind = CoverPicture.board()
  private image: HTMLImageElement | null = null
  private url = ''
  private progress = 1
  private isDirty = false
  /** 有东西可画了 */
  isReady = false

  private static board(): HTMLCanvasElement {
    const canvas = document.createElement('canvas')
    canvas.width = canvas.height = SIZE
    return canvas
  }

  /** 换一张。`onReady` 在新的那张可以画时调用；载入失败就继续用旧的 */
  load(url: string, onReady: () => void): void {
    if (url === this.url) return
    this.url = url
    if (!url) {
      this.isReady = false
      this.image = null
      return
    }
    const image = new Image()
    if (!/^(?:data|blob):/.test(url)) image.crossOrigin = 'anonymous'
    image.referrerPolicy = 'no-referrer'
    image.onload = () => {
      if (url !== this.url) return
      this.show(image)
      onReady()
    }
    image.src = url
  }

  private show(image: HTMLImageElement): void {
    this.behind.getContext('2d')?.drawImage(this.front, 0, 0)
    this.image = image
    this.progress = this.isReady ? 0 : 1
    this.isReady = true
    this.paint()
  }

  private paint(): void {
    const board = this.front.getContext('2d')
    if (!board || !this.image) return
    const [x, y, side] = centeredSquare(sideOf(this.image.naturalWidth), sideOf(this.image.naturalHeight))
    board.clearRect(0, 0, SIZE, SIZE)
    if (this.progress < 1) board.drawImage(this.behind, 0, 0)
    board.globalAlpha = this.progress
    board.drawImage(this.image, x, y, side, side, 0, 0, SIZE, SIZE)
    board.globalAlpha = 1
    this.isDirty = true
  }

  get isFading(): boolean {
    return this.progress < 1
  }

  /** 走一步，变了才给出要重新交给显卡的画布 */
  advance(seconds: number): HTMLCanvasElement | null {
    if (this.isFading) {
      this.progress = Math.min(1, this.progress + seconds / FADE_SECONDS)
      this.paint()
    }
    if (!this.isDirty) return null
    this.isDirty = false
    return this.front
  }

  /** 显卡的画布重新建过，要再交一次 */
  again(): void {
    this.isDirty = this.isReady
  }
}
