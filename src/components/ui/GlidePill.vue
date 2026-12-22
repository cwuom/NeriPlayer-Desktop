<script setup lang="ts">
// 列表的悬停底色：整个列表共用一块，指针移到哪一行就滑到哪一行，不是每行各自亮灭。
// 放进可定位（position: relative）的容器里，行上标 data-glide，或用 selector 指明哪些是行。
// 传了 follow 时改为跟随带 data-glide-active 的那一行（侧栏的当前页），值变化时滑过去
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'

const props = withDefaults(defineProps<{ follow?: string; selector?: string }>(), { follow: undefined, selector: '[data-glide]' })

const pillRef = ref<HTMLElement | null>(null)
const shown = ref(false)
let container: HTMLElement | null = null
let resizeObserver: ResizeObserver | null = null
let listObserver: MutationObserver | null = null

function moveTo(item: HTMLElement, instant = false) {
  const pill = pillRef.value
  if (!pill || !container) return
  const host = container.getBoundingClientRect()
  const rect = item.getBoundingClientRect()
  // 从外面进来时直接出现在那一行，在列表里移动才滑过去；容器在变宽变窄时要贴着行走，不能慢半拍
  const jump = instant || !shown.value
  if (jump) pill.style.transition = 'none'
  pill.style.width = `${rect.width}px`
  pill.style.height = `${rect.height}px`
  pill.style.transform = `translate(${rect.left - host.left + container.scrollLeft}px, ${rect.top - host.top + container.scrollTop}px)`
  if (jump) {
    void pill.offsetWidth
    pill.style.transition = ''
  }
  shown.value = true
}

function onPointerOver(event: PointerEvent) {
  const item = (event.target as Element).closest<HTMLElement>(props.selector)
  if (item && container?.contains(item)) moveTo(item)
}
const hide = () => { shown.value = false }

function followActive(instant = false) {
  const item = container?.querySelector<HTMLElement>('[data-glide-active]')
  if (item) moveTo(item, instant)
  else hide()
}

onMounted(() => {
  container = pillRef.value?.parentElement ?? null
  if (!container) return
  if (props.follow === undefined) {
    container.addEventListener('pointerover', onPointerOver)
    container.addEventListener('pointerleave', hide)
    return
  }
  followActive(true)
  resizeObserver = new ResizeObserver(() => followActive(true))
  resizeObserver.observe(container)
  // 行增减、换位置时重新对齐
  listObserver = new MutationObserver(() => followActive())
  listObserver.observe(container, { childList: true, subtree: true })
})
watch(() => props.follow, () => void nextTick(() => followActive()))
onBeforeUnmount(() => {
  container?.removeEventListener('pointerover', onPointerOver)
  container?.removeEventListener('pointerleave', hide)
  resizeObserver?.disconnect()
  listObserver?.disconnect()
})
</script>

<template>
  <span ref="pillRef" class="glide-pill" :class="{ shown, active: follow !== undefined }" aria-hidden="true" />
</template>

<style scoped lang="scss">
.glide-pill {
  position: absolute;
  top: 0;
  left: 0;
  z-index: 0;
  border-radius: var(--glide-radius, var(--radius-md));
  background: var(--glide-color, var(--state-hover));
  opacity: 0;
  pointer-events: none;
  transition: transform 260ms var(--spring-soft), width 260ms var(--spring-soft), height 200ms var(--spring-soft), opacity 140ms ease-out;

  &.shown { opacity: 1; }
  &.active {
    background: color-mix(in srgb, var(--md-primary) 14%, transparent);
    transition-duration: 380ms, 380ms, 260ms, 160ms;
  }
}
</style>
