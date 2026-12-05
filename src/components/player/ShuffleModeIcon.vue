<script setup lang="ts">
import { ref, watch } from 'vue'
import type { ShuffleButtonMode } from '@/modules/playback/heartbeat'

// 与 Android ic_heartbeat_pulse_24 同一套线稿：心形轮廓 + 内部心电折线，
// 不用实心爱心，避免和「收藏」混淆
const HEART_PATH = 'M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35z'
const ECG_PATH = 'M7.6 11.2h2.2l1-2.6 1.7 5.6 1.1-3.4.9 1.6h2.3'

const props = withDefaults(defineProps<{
  mode: ShuffleButtonMode
  /** 默认档且心动可用时，在随机图标右下角挂一个心跳角标，提示这里还能切到心动 */
  badge?: boolean
  /** 刚开启心动、第一批推荐还没回来 */
  searching?: boolean
  playing?: boolean
  size?: number
}>(), { badge: false, searching: false, playing: false, size: 24 })

// 只有用户在界面上切进心动档才播放描线入场，冷启动恢复出来的心动档直接静态显示
const celebrate = ref(false)
watch(() => props.mode, (mode, previous) => {
  celebrate.value = mode === 'heartbeat' && previous !== 'heartbeat'
})
</script>

<template>
  <span
    class="smi"
    :class="{
      'smi--badge': badge && mode === 'off',
      'smi--celebrate': celebrate,
      'smi--searching': searching,
      'smi--beating': playing && !searching,
    }"
    :style="{ '--smi-size': `${size}px` }"
    aria-hidden="true"
  >
    <Transition name="smi-swap">
      <span v-if="mode !== 'heartbeat'" key="shuffle" class="smi-layer">
        <span class="material-symbols-rounded smi-shuffle">shuffle</span>
        <svg class="smi-badge" viewBox="0 0 24 24">
          <path class="smi-heart" :d="HEART_PATH" />
          <path class="smi-ecg" :d="ECG_PATH" />
        </svg>
      </span>
      <span v-else key="heartbeat" class="smi-layer">
        <span class="smi-ripple" />
        <svg class="smi-heartbeat" viewBox="0 0 24 24">
          <g class="smi-beat">
            <path class="smi-heart" pathLength="1" :d="HEART_PATH" />
            <path class="smi-ecg" pathLength="1" :d="ECG_PATH" />
          </g>
        </svg>
      </span>
    </Transition>
  </span>
</template>

<style scoped lang="scss">
@property --smi-cut {
  syntax: '<length>';
  inherits: true;
  initial-value: 0px;
}

.smi {
  --smi-badge: calc(var(--smi-size) * 0.55);
  --smi-ease: cubic-bezier(0.22, 1, 0.36, 1);
  position: relative;
  display: inline-grid;
  width: var(--smi-size);
  height: var(--smi-size);
  flex: none;
  transition: --smi-cut 260ms var(--smi-ease);
}

.smi-layer {
  grid-area: 1 / 1;
  position: relative;
  display: block;
  width: 100%;
  height: 100%;
}

.smi-shuffle {
  display: block;
  width: 100%;
  height: 100%;
  font-size: var(--smi-size);
  line-height: 1;
  // 角标底下挖一个圆：背景是封面取色的渐变，没法用固定底色垫开
  mask: radial-gradient(
    circle at calc(100% - var(--smi-badge) / 2) calc(100% - var(--smi-badge) / 2),
    transparent var(--smi-cut),
    #000 calc(var(--smi-cut) + 0.5px)
  );
}

.smi--badge {
  --smi-cut: calc(var(--smi-badge) * 0.62);
}

.smi-badge {
  position: absolute;
  right: 0;
  bottom: 0;
  width: var(--smi-badge);
  height: var(--smi-badge);
  opacity: 0;
  transform: scale(0.4);
  transform-origin: 70% 70%;
  transition: opacity 200ms ease, transform 320ms var(--smi-ease);

  .smi--badge & {
    opacity: 1;
    transform: scale(1);
  }

  .smi-heart { stroke-width: 2.6; }
  .smi-ecg { display: none; }
}

svg {
  overflow: visible;
  fill: none;
  stroke: currentColor;
  stroke-linecap: round;
  stroke-linejoin: round;
}

.smi-heartbeat {
  display: block;
  width: 100%;
  height: 100%;
}

.smi-heartbeat .smi-heart { stroke-width: 1.9; }
.smi-heartbeat .smi-ecg { stroke-width: 1.55; }

.smi-beat {
  transform-box: fill-box;
  transform-origin: 50% 55%;
}

// 入场：心形先描出轮廓，心电线随后划过，外圈荡开一道涟漪
.smi--celebrate {
  .smi-heartbeat .smi-heart {
    stroke-dasharray: 1;
    animation: smi-draw 560ms var(--smi-ease) both;
  }

  .smi-heartbeat .smi-ecg {
    stroke-dasharray: 1;
    animation: smi-draw 420ms var(--smi-ease) 260ms both;
  }

  .smi-ripple { animation: smi-ripple 720ms var(--smi-ease) 120ms both; }
}

.smi-ripple {
  position: absolute;
  inset: -30%;
  border-radius: 50%;
  border: 1.5px solid currentColor;
  opacity: 0;
  pointer-events: none;
}

// 播放中：一长一短的「扑通」，间隔接近静息心率，峰值带一点柔光
.smi--beating .smi-beat {
  animation: smi-lub-dub 1.6s cubic-bezier(0.4, 0, 0.2, 1) infinite;
}

.smi--celebrate.smi--beating .smi-beat { animation-delay: 700ms; }

.smi--beating .smi-heartbeat {
  animation: smi-glow 1.6s cubic-bezier(0.4, 0, 0.2, 1) infinite;
}

// 寻找推荐：心电线来回扫描，心形轻轻呼吸
.smi--searching {
  .smi-heartbeat .smi-heart { animation: smi-breathe 1.4s ease-in-out infinite; }

  .smi-heartbeat .smi-ecg {
    stroke-dasharray: 0.34 0.66;
    animation: smi-scan 1.1s cubic-bezier(0.45, 0, 0.55, 1) infinite;
  }
}

.smi-swap-enter-active,
.smi-swap-leave-active {
  transition:
    opacity 220ms ease,
    transform 360ms var(--smi-ease),
    filter 260ms ease;
}

.smi-swap-enter-from {
  opacity: 0;
  transform: scale(0.55) rotate(-14deg);
  filter: blur(2px);
}

.smi-swap-leave-to {
  opacity: 0;
  transform: scale(1.25) rotate(10deg);
  filter: blur(2px);
}

@keyframes smi-draw {
  from { stroke-dashoffset: 1; }
  to { stroke-dashoffset: 0; }
}

@keyframes smi-ripple {
  0% { opacity: 0.55; transform: scale(0.5); }
  100% { opacity: 0; transform: scale(1.15); }
}

@keyframes smi-lub-dub {
  0%, 36%, 100% { transform: scale(1); }
  9% { transform: scale(1.14); }
  18% { transform: scale(0.98); }
  26% { transform: scale(1.07); }
}

@keyframes smi-glow {
  0%, 40%, 100% { filter: drop-shadow(0 0 0 transparent); }
  10% { filter: drop-shadow(0 0 5px color-mix(in srgb, currentColor 55%, transparent)); }
}

@keyframes smi-breathe {
  0%, 100% { opacity: 1; }
  50% { opacity: 0.45; }
}

@keyframes smi-scan {
  from { stroke-dashoffset: 1; }
  to { stroke-dashoffset: 0; }
}

@media (prefers-reduced-motion: reduce) {
  .smi,
  .smi-badge,
  .smi-swap-enter-active,
  .smi-swap-leave-active { transition-duration: 1ms; }

  .smi--celebrate .smi-heartbeat .smi-heart,
  .smi--celebrate .smi-heartbeat .smi-ecg,
  .smi--celebrate .smi-ripple,
  .smi--beating .smi-beat,
  .smi--beating .smi-heartbeat,
  .smi--searching .smi-heartbeat .smi-heart,
  .smi--searching .smi-heartbeat .smi-ecg { animation: none; }

  .smi--searching .smi-heartbeat .smi-heart { opacity: 0.6; }
}
</style>
