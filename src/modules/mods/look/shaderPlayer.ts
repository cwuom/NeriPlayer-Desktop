/**
 * 让一个模组着色器动起来
 *
 * 和歌词、内置背景共用一个帧循环。暂停以后等音量落下来就停表；看不见、被挡住时也停。
 * 掉帧时先降分辨率，再降到一半帧率，还是画不动就叫停
 */
import { cancelFrame, LOW_PERFORMANCE_INTERVAL_MS, scheduleFrame } from '@/utils/frameLoop'
import type { TranslatedShader } from './agsl/translate'
import type { CoverPicture } from './coverPicture'
import { ModFrameGuard } from './frameGuard'
import { ShaderPainter } from './glProgram'
import { liveSound, type LiveSoundFrame } from './liveSound'
import { SoundStrips, SPECTRUM, WAVEFORM } from './sound'
import { momentValues, ShaderClock, uniformValues } from './uniforms'

const FRAME_MS = 1000 / 60
const REDUCED_DETAIL = 0.6
/** 省电模式和内置背景一样，只画一半的分辨率 */
const LOW_DETAIL = 0.5
const LONGEST_STEP = 0.1
/** 刚打开就是暂停的话，也先画一会儿：开头往往什么都没有，也还不知道它稳不稳 */
const SHORTEST_SECONDS = 2
/** 系统里关掉了动画时，停在第几秒 */
const STILL_SECONDS = 8

export const IMAGE = 'image'

export interface ShaderScene {
  playing: boolean
  audioReactive: boolean
  /** 播放控制命令序号，避免 seek 或切歌时复用旧频谱 */
  soundRevision: number
  level: number
  beat: number
  accent: readonly number[]
}

export interface ShaderPlayerOptions {
  /** 画布短边最多多少像素。雪花、极光这些内容本来就柔和，再细看不出区别，只会让显卡多干几倍的活 */
  pixels: number
  patience: number
  isLowPerformance: boolean
  /** 只画一张不动的 */
  isStill: boolean
  cover: CoverPicture | null
  scene: () => ShaderScene
  onDrawn: () => void
  onSmooth: () => void
  onTooSlow: () => void
}

const limited = (value: number): number => Math.min(1, Math.max(0, value))

export class ShaderPlayer {
  private readonly clock = new ShaderClock()
  private readonly guard: ModFrameGuard
  private readonly strips: SoundStrips | null
  private painter: ShaderPainter
  private given: Record<string, number[]> = {}
  private size: readonly [width: number, height: number] = [0, 0]
  private handle = 0
  private previousMs = 0
  private nextAt = 0
  private detail: number
  private intervalMs = FRAME_MS
  private isAwake = true
  private soundRevision: number | undefined
  private soundGeneration: number | undefined

  /** 着色器不能用时抛 ShaderProblem */
  constructor(
    private readonly gl: WebGLRenderingContext, private readonly shader: TranslatedShader,
    private readonly options: ShaderPlayerOptions,
  ) {
    this.guard = new ModFrameGuard(options.patience, options.isLowPerformance ? LOW_PERFORMANCE_INTERVAL_MS : 0)
    this.detail = options.isLowPerformance ? LOW_DETAIL : 1
    this.strips = shader.children.some(child => child === SPECTRUM || child === WAVEFORM) ? new SoundStrips() : null
    this.painter = new ShaderPainter(gl, shader)
    if (options.isStill) this.advance(STILL_SECONDS)
  }

  /** 模组给的值变了，着色器还是那一个 */
  give(uniforms: Readonly<Record<string, unknown>> | null): void {
    this.given = uniformValues(this.shader.uniforms, uniforms)
    this.wake()
  }

  /** 画布在屏幕上占多少像素 */
  resize(width: number, height: number): void {
    this.size = [width, height]
    this.wake()
  }

  /** 有东西变了，至少再画一帧 */
  wake(): void {
    if (this.handle || !this.isAwake) return
    this.guard.rest()
    this.previousMs = this.nextAt = 0
    this.handle = scheduleFrame(this.tick)
  }

  setAwake(isAwake: boolean): void {
    this.isAwake = isAwake
    if (isAwake) this.wake()
    else this.sleep()
  }

  sleep(): void {
    cancelFrame(this.handle)
    this.handle = 0
  }

  /** 显卡重置以后重新来过 */
  restore(): void {
    this.painter = new ShaderPainter(this.gl, this.shader)
    this.options.cover?.again()
    this.wake()
  }

  private readonly tick = (nowMs: number): void => {
    this.handle = 0
    if (!this.isAwake) return
    if (nowMs >= this.nextAt - 2) this.paint(nowMs)
    if (this.options.isStill) this.finishStill()
    else if (this.keepsGoing(nowMs)) this.handle = scheduleFrame(this.tick)
  }

  private finishStill(): void {
    this.options.onSmooth()
    if (this.options.cover?.isFading) this.handle = scheduleFrame(this.tick)
  }

  private keepsGoing(nowMs: number): boolean {
    const verdict = this.guard.onFrame(nowMs)
    if (verdict === 'stop') {
      this.isAwake = false
      this.options.onTooSlow()
      return false
    }
    if (verdict === 'smooth') this.options.onSmooth()
    if (verdict === 'slow') this.degrade()
    return !this.isSettled
  }

  private degrade(): void {
    if (this.detail > REDUCED_DETAIL) this.detail = REDUCED_DETAIL
    else this.intervalMs = FRAME_MS * 2
  }

  private get isSettled(): boolean {
    return !this.options.scene().playing && this.clock.isQuiet && this.clock.time >= SHORTEST_SECONDS
      && !this.options.cover?.isFading
  }

  private sampleSound(scene: ShaderScene): LiveSoundFrame | null {
    return scene.playing && scene.audioReactive && !this.options.isStill ? liveSound.read(scene.soundRevision) : null
  }

  private advance(seconds: number): void {
    const scene = this.options.scene()
    const { playing, level, beat, soundRevision } = scene
    this.clock.advance(seconds, playing ? limited(level) : 0, playing ? limited(beat) : 0)
    if (!this.strips) return
    if (soundRevision !== this.soundRevision) {
      this.soundRevision = soundRevision
      this.strips.advance(0, null)
    }
    const frame = this.sampleSound(scene)
    const generation = frame?.generation
    if (generation !== this.soundGeneration) {
      this.soundGeneration = generation
      this.strips.advance(0, null)
    }
    this.strips.advance(seconds, frame)
  }

  private paint(nowMs: number): void {
    const seconds = this.previousMs ? Math.min((nowMs - this.previousMs) / 1000, LONGEST_STEP) : 0
    this.previousMs = nowMs
    this.nextAt = nowMs - this.nextAt < this.intervalMs ? this.nextAt + this.intervalMs : nowMs + this.intervalMs
    if (!this.options.isStill) this.advance(seconds)
    const [width, height] = this.fit()
    if (!width || !height) return
    this.pictures(seconds)
    this.painter.give(this.given)
    this.painter.give(momentValues(this.shader.uniforms, {
      resolution: [width, height], time: this.clock.time, level: this.clock.level, beat: this.clock.beat,
      // 播放页永远是深色的
      accent: this.options.scene().accent, dark: true,
    }))
    this.painter.draw(width, height)
    this.options.onDrawn()
  }

  /** 先画在小一些的画布上，由浏览器放大到原来的大小 */
  private fit(): [number, number] {
    const [width, height] = this.size
    const scale = Math.min(1, this.options.pixels / Math.max(1, Math.min(width, height))) * this.detail
    const fitted: [number, number] = [Math.round(width * scale), Math.round(height * scale)]
    const { canvas } = this.gl
    // 重设尺寸会重新分配画布，没变就不碰
    if (canvas.width !== fitted[0]) canvas.width = fitted[0]
    if (canvas.height !== fitted[1]) canvas.height = fitted[1]
    return fitted
  }

  private pictures(seconds: number): void {
    const picture = this.options.cover?.advance(seconds)
    if (picture) this.painter.picture(IMAGE, picture)
    if (!this.strips) return
    this.painter.strip(SPECTRUM, this.strips.spectrum)
    this.painter.strip(WAVEFORM, this.strips.waveform)
  }
}
