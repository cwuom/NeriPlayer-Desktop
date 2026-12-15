import { onBeforeUnmount, onMounted, ref, watchEffect, type Ref } from 'vue'

/**
 * 进度条的填充段与拖动点：播放进度逐帧变化，直接写 transform，不经模板。
 *
 * 只在进度条移动满一个物理像素时才写。三分钟的歌在 1000 px 宽的进度条上每秒只走约 6 px，
 * 逐帧写 transform 会让 WebKit 每秒合成 60 次；Linux 上 WebKitGTK 没有 GPU 加速时
 * （虚拟机、兼容模式、部分显卡驱动）每次都是整窗软件合成，光是播放就能占满一个核。
 */

interface Styled {
  style: { transform: string }
}

const clampUnit = (value: number) => Math.min(1, Math.max(0, value))

/**
 * 把 0..1 的进度对齐到轨道的物理像素；轨道宽度未知时原样返回（限制在 0..1）。
 * 两端原样保留；轨道的物理宽度不是整数（如 1002 px × 1.25）时，取整可能越过末端，结果再限制一次
 */
export function snapProgressToPixels(progress: number, trackWidth: number, pixelRatio: number): number {
  const clamped = Number.isFinite(progress) ? clampUnit(progress) : 0
  if (clamped === 0 || clamped === 1) return clamped
  const pixels = trackWidth * (pixelRatio > 0 ? pixelRatio : 1)
  if (!(pixels > 0) || !Number.isFinite(pixels)) return clamped
  return clampUnit(Math.round(clamped * pixels) / pixels)
}

/**
 * 返回写样式的函数：对齐后的进度和目标元素都没变时什么都不写。
 * 元素换了（重新挂载）时即使进度相同也要写，新元素上还没有样式
 */
export function createProgressBarWriter() {
  let lastProgress = Number.NaN
  let lastFill: Styled | null | undefined
  let lastThumb: Styled | null | undefined
  return function write(
    progress: number,
    trackWidth: number,
    pixelRatio: number,
    fill: Styled | null | undefined,
    thumb: Styled | null | undefined,
  ): boolean {
    const snapped = snapProgressToPixels(progress, trackWidth, pixelRatio)
    if (snapped === lastProgress && fill === lastFill && thumb === lastThumb) return false
    lastProgress = snapped
    lastFill = fill
    lastThumb = thumb
    if (fill) fill.style.transform = `scaleX(${snapped})`
    if (thumb) thumb.style.transform = `translateX(${snapped * 100}%)`
    return true
  }
}

/** 组件里用：跟踪轨道宽度，进度变化时按像素对齐后写到填充段与拖动点 */
export function useProgressBarFill(options: {
  track: Ref<HTMLElement | undefined>
  fill: Ref<HTMLElement | undefined>
  thumb: Ref<HTMLElement | undefined>
  progress: () => number
}) {
  const trackWidth = ref(0)
  const write = createProgressBarWriter()
  let observer: ResizeObserver | null = null

  onMounted(() => {
    const track = options.track.value
    if (!track) return
    trackWidth.value = track.getBoundingClientRect().width
    if (typeof ResizeObserver !== 'function') return
    observer = new ResizeObserver((entries) => {
      const width = entries[entries.length - 1]?.contentRect.width
      if (width !== undefined) trackWidth.value = width
    })
    observer.observe(track)
  })
  onBeforeUnmount(() => {
    observer?.disconnect()
    observer = null
  })

  watchEffect(() => {
    write(
      options.progress(),
      trackWidth.value,
      typeof window === 'undefined' ? 1 : window.devicePixelRatio || 1,
      options.fill.value,
      options.thumb.value,
    )
  }, { flush: 'post' })
}
