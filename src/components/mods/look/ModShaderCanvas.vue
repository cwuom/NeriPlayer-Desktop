<script setup lang="ts">
// 模组的一个着色器，铺满外面的那一层。只是画，点不到它
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { afterPageLeaves } from '@/modules/layout/afterPageLeaves'
import { ShaderProblem } from '@/modules/mods/look/agsl/tokens'
import { translateShader } from '@/modules/mods/look/agsl/translate'
import type { OwnedEffect } from '@/modules/mods/look/appearance'
import { CoverPicture } from '@/modules/mods/look/coverPicture'
import { ShaderPlayer } from '@/modules/mods/look/shaderPlayer'
import { SPECTRUM, WAVEFORM } from '@/modules/mods/look/sound'
import { useModLookStore } from '@/stores/mods/look'
import { useSettingsStore } from '@/stores/settings'
import { createLogger } from '@/utils/logger'
import type { ModScene } from './modVisuals'

const props = withDefaults(defineProps<{
  effect: OwnedEffect
  /** 播放页现在的样子 */
  scene: ModScene
  /** 连续几段时间都画不动才停掉，越要紧的越大 */
  patience: number
  /** 画布短边最多多少像素 */
  pixels: number
  /** 画的是封面本身：能取到封面，不淡入 */
  isCover?: boolean
}>(), { isCover: false })
const emit = defineEmits<{
  /** 画出来了没有。封面效果用它来藏起原来的封面 */
  shown: [isShown: boolean]
}>()

const log = createLogger('mods')
const look = useModLookStore()
const settings = useSettingsStore()
const canvas = ref<HTMLCanvasElement>()
const isShown = ref(false)
const cover = props.isCover ? new CoverPicture() : null
let gl: WebGLRenderingContext | null = null
let player: ShaderPlayer | null = null
let observer: ResizeObserver | null = null
let hasBegun = false

function show(value: boolean): void {
  if (isShown.value === value) return
  isShown.value = value
  emit('shown', value)
}

const canMove = (): boolean => !document.hidden && !props.scene.suspended
const followPage = (): void => player?.setAwake(canMove())

function fail(error: unknown): void {
  // 只有着色器自己的问题才怪模组
  if (error instanceof ShaderProblem) look.stopEffect(props.effect, error.message)
  else log.error('a mod effect could not be drawn:', error)
}

function create(element: HTMLCanvasElement): ShaderPlayer | null {
  const shader = translateShader(props.effect.effect.shader)
  gl = element.getContext('webgl', { alpha: true, antialias: false, depth: false, premultipliedAlpha: true })
  if (!gl) return null
  if (shader.children.some(child => child === SPECTRUM || child === WAVEFORM)) {
    look.mention(props.effect.modId, 'spectrum and waveform are estimated from the loudness on computers')
  }
  return new ShaderPlayer(gl, shader, {
    pixels: props.pixels,
    patience: props.patience,
    isLowPerformance: settings.lowPerformanceMode,
    isStill: window.matchMedia('(prefers-reduced-motion: reduce)').matches,
    cover,
    scene: () => ({
      playing: props.scene.playing, level: props.scene.level(), beat: props.scene.beat(), accent: props.scene.accent,
    }),
    onDrawn: () => show(!cover || cover.isReady),
    onSmooth: () => look.passTrial(props.effect),
    onTooSlow: () => look.stopSlowEffect(props.effect),
  })
}

function start(): void {
  const element = canvas.value
  if (!element) return
  // 先记一笔再编译：显卡驱动也可能在编译时出错
  hasBegun = look.beginTrial(props.effect)
  if (!hasBegun) return
  try {
    player = create(element)
  } catch (error) {
    fail(error)
    return
  }
  player?.give(props.effect.effect.uniforms)
  measure()
  followPage()
}

function measure(): void {
  const element = canvas.value
  if (!element) return
  const density = window.devicePixelRatio || 1
  player?.resize(element.clientWidth * density, element.clientHeight * density)
}

/** 睡眠唤醒、换显卡会丢掉画布，等它回来再接着画。试画的时候丢了，多半就是这个着色器弄的 */
function handleLost(event: Event): void {
  event.preventDefault()
  show(false)
  player?.setAwake(false)
  if (look.isOnTrial(props.effect)) look.stopEffect(props.effect, 'the graphics driver was reset while it was on trial')
}

function handleRestored(): void {
  try {
    player?.restore()
    followPage()
  } catch (error) {
    fail(error)
  }
}

watch(() => props.effect.effect.uniforms, uniforms => player?.give(uniforms))
watch(() => [props.scene.playing, props.scene.suspended, props.scene.accent], followPage)
watch(() => props.scene.coverUrl, url => {
  cover?.load(url, () => player?.wake())
  if (cover && !cover.isReady) show(false)
}, { immediate: true })

onMounted(() => {
  start()
  document.addEventListener('visibilitychange', followPage)
  canvas.value?.addEventListener('webglcontextlost', handleLost)
  canvas.value?.addEventListener('webglcontextrestored', handleRestored)
  if (!canvas.value || typeof ResizeObserver === 'undefined') return
  observer = new ResizeObserver(measure)
  observer.observe(canvas.value)
})

onBeforeUnmount(() => {
  document.removeEventListener('visibilitychange', followPage)
  canvas.value?.removeEventListener('webglcontextlost', handleLost)
  canvas.value?.removeEventListener('webglcontextrestored', handleRestored)
  observer?.disconnect()
  player?.sleep()
  if (hasBegun) look.endTrial(props.effect)
  show(false)
  // 能同时开着的画布有上限。丢掉的一刻画面就空了，要等页面滑出去
  const leaving = gl
  if (leaving) afterPageLeaves(() => leaving.getExtension('WEBGL_lose_context')?.loseContext())
})
</script>

<template>
  <canvas
    ref="canvas"
    class="mod-shader"
    :class="{ 'mod-shader--cover': isCover }"
    :style="{ opacity: isShown ? Math.min(1, Math.max(0, effect.effect.alpha)) : 0 }"
    aria-hidden="true"
  />
</template>

<style scoped>
.mod-shader {
  position: absolute;
  top: 0;
  left: 0;
  width: 100%;
  height: 100%;
  pointer-events: none;
  transition: opacity 800ms linear;
}

.mod-shader--cover { transition: none; }

@media (prefers-reduced-motion: reduce) {
  .mod-shader { transition: none; }
}
</style>
