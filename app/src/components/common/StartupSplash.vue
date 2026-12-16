<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'

const props = withDefaults(
  defineProps<{
    ready: boolean
    statusText?: string
    version?: string
  }>(),
  {
    statusText: '正在初始化地图引擎…',
    version: 'v1.0.1',
  },
)

const emit = defineEmits<{
  done: []
}>()

const MIN_SHOW_MS = 1450
const MAX_WAIT_MS = 3200
const EXIT_MS = 420

const leaving = ref(false)
const minElapsed = ref(false)
const canSkip = ref(false)
const progress = ref(18)

let minTimer: ReturnType<typeof setTimeout> | null = null
let skipTimer: ReturnType<typeof setTimeout> | null = null
let maxTimer: ReturnType<typeof setTimeout> | null = null
let exitTimer: ReturnType<typeof setTimeout> | null = null
let progressTimer: ReturnType<typeof setInterval> | null = null

function clearTimers(): void {
  if (minTimer) clearTimeout(minTimer)
  if (skipTimer) clearTimeout(skipTimer)
  if (maxTimer) clearTimeout(maxTimer)
  if (exitTimer) clearTimeout(exitTimer)
  if (progressTimer) clearInterval(progressTimer)
  minTimer = null
  skipTimer = null
  maxTimer = null
  exitTimer = null
  progressTimer = null
}

function beginExit(): void {
  if (leaving.value) return
  progress.value = 100
  leaving.value = true
  if (progressTimer) {
    clearInterval(progressTimer)
    progressTimer = null
  }
  exitTimer = setTimeout(() => {
    emit('done')
  }, EXIT_MS)
}

function tryFinish(): void {
  if (minElapsed.value && props.ready) {
    beginExit()
  }
}

function onSkip(): void {
  if (!canSkip.value || leaving.value) return
  beginExit()
}

function onKeyDown(ev: KeyboardEvent): void {
  if (ev.key === 'Escape' || ev.key === ' ' || ev.key === 'Enter') {
    onSkip()
  }
}

watch(
  () => props.ready,
  (isReady) => {
    if (isReady && progress.value < 88) {
      progress.value = 88
    }
    tryFinish()
  },
)

onMounted(() => {
  const reducedMotion = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false
  const minMs = reducedMotion ? 320 : MIN_SHOW_MS

  window.addEventListener('keydown', onKeyDown)

  progressTimer = setInterval(() => {
    if (leaving.value) return
    const cap = props.ready ? 96 : 82
    if (progress.value < cap) {
      const step = props.ready ? 7 : 4.5
      progress.value = Math.min(cap, progress.value + step)
    }
  }, 60)

  skipTimer = setTimeout(() => {
    canSkip.value = true
  }, 350)

  minTimer = setTimeout(() => {
    minElapsed.value = true
    tryFinish()
  }, minMs)

  maxTimer = setTimeout(() => {
    beginExit()
  }, MAX_WAIT_MS)
})

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeyDown)
  clearTimers()
})
</script>

<template>
  <div
    class="smk-splash"
    :class="{ 'is-leaving': leaving }"
    role="status"
    aria-live="polite"
    aria-label="麻雀地图工具箱启动中"
    @click="onSkip"
  >
    <!-- 背景经纬网格与中心柔和径向光晕 -->
    <div class="smk-splash-grid" />
    <div class="smk-splash-glow" />

    <!-- 中心制图罗盘与经纬环徽标 -->
    <div class="smk-splash-core">
      <div class="smk-splash-emblem">
        <div class="smk-splash-ripple" />
        <div class="smk-splash-ripple smk-splash-ripple-2" />

        <svg
          class="smk-splash-svg"
          viewBox="0 0 120 120"
          fill="none"
          xmlns="http://www.w3.org/2000/svg"
          aria-hidden="true"
        >
          <!-- 外圈精密经纬刻度环 -->
          <circle
            class="smk-ring-outer"
            cx="60"
            cy="60"
            r="52"
            stroke="currentColor"
            stroke-width="1.5"
            stroke-dasharray="327"
          />
          <circle
            class="smk-ring-dashed"
            cx="60"
            cy="60"
            r="43"
            stroke="currentColor"
            stroke-width="1"
            stroke-dasharray="3 5"
          />

          <!-- 经线与纬线弧 -->
          <ellipse
            class="smk-meridian"
            cx="60"
            cy="60"
            rx="24"
            ry="43"
            stroke="currentColor"
            stroke-width="1.25"
            stroke-dasharray="220"
          />
          <line
            class="smk-axis"
            x1="17"
            y1="60"
            x2="103"
            y2="60"
            stroke="currentColor"
            stroke-width="1.15"
            stroke-dasharray="90"
          />

          <!-- 四向定位刻度 -->
          <g class="smk-ticks" stroke="currentColor" stroke-width="2" stroke-linecap="round">
            <line x1="60" y1="3" x2="60" y2="11" />
            <line x1="60" y1="109" x2="60" y2="117" />
            <line x1="3" y1="60" x2="11" y2="60" />
            <line x1="109" y1="60" x2="117" y2="60" />
          </g>

          <!-- 中心罗盘指针 / 飞雀折翼徽章 -->
          <g class="smk-needle">
            <polygon
              points="60,22 71,60 60,53 49,60"
              fill="var(--smk-accent)"
            />
            <polygon
              points="60,98 49,60 60,67 71,60"
              fill="var(--smk-ink)"
              fill-opacity="0.22"
            />
            <circle cx="60" cy="60" r="4.5" fill="var(--smk-bg)" stroke="var(--smk-ink)" stroke-width="2.2" />
          </g>
        </svg>
      </div>

      <!-- 品牌字标 -->
      <div class="smk-splash-brand">
        <div class="smk-splash-title">麻雀地图工具箱</div>
        <div class="smk-splash-sub smk-mono">SPARROW MAP KIT</div>
      </div>

      <!-- 底部精细启动进度条与状态 -->
      <div class="smk-splash-footer">
        <div class="smk-splash-bar-track">
          <div class="smk-splash-bar-fill" :style="{ width: `${progress}%` }" />
        </div>
        <div class="smk-splash-meta">
          <span class="smk-splash-status">{{ statusText }}</span>
          <span class="smk-mono smk-splash-ver">{{ version }}</span>
        </div>
      </div>
    </div>

    <div class="smk-splash-corner smk-mono">
      WGS84 · GCJ02 · CGCS2000 · TILE ENGINE
    </div>
  </div>
</template>

<style scoped>
.smk-splash {
  position: fixed;
  inset: 0;
  z-index: 9999;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--smk-bg);
  color: var(--smk-text);
  overflow: hidden;
  user-select: none;
  cursor: default;
  transition:
    opacity 0.42s cubic-bezier(0.22, 1, 0.36, 1),
    transform 0.42s cubic-bezier(0.22, 1, 0.36, 1),
    filter 0.42s cubic-bezier(0.22, 1, 0.36, 1);
}

.smk-splash.is-leaving {
  opacity: 0;
  transform: scale(1.03);
  filter: blur(4px);
  pointer-events: none;
}

.smk-splash-grid {
  position: absolute;
  inset: -40px;
  background-image:
    linear-gradient(to right, var(--smk-canvas-grid) 1px, transparent 1px),
    linear-gradient(to bottom, var(--smk-canvas-grid) 1px, transparent 1px);
  background-size: 44px 44px;
  mask-image: radial-gradient(circle at center, rgba(0, 0, 0, 0.9) 0%, transparent 72%);
  animation: smk-grid-drift 1.6s cubic-bezier(0.22, 1, 0.36, 1) forwards;
}

.smk-splash-glow {
  position: absolute;
  width: 440px;
  height: 440px;
  border-radius: 999px;
  background: radial-gradient(
    circle,
    var(--smk-accent-soft) 0%,
    transparent 68%
  );
  filter: blur(18px);
  animation: smk-glow-in 0.9s ease-out forwards;
}

.smk-splash-core {
  position: relative;
  z-index: 2;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 20px;
  padding: 24px;
}

.smk-splash-emblem {
  position: relative;
  width: 112px;
  height: 112px;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--smk-ink);
}

.smk-splash-svg {
  width: 104px;
  height: 104px;
  overflow: visible;
}

.smk-splash-ripple {
  position: absolute;
  inset: 6px;
  border-radius: 999px;
  border: 1.5px solid var(--smk-accent);
  opacity: 0;
  animation: smk-ripple 1.4s cubic-bezier(0.16, 1, 0.3, 1) 0.35s forwards;
}

.smk-splash-ripple-2 {
  animation-delay: 0.58s;
}

.smk-ring-outer {
  stroke-dashoffset: 327;
  transform-origin: 60px 60px;
  transform: rotate(-90deg);
  animation: smk-stroke-draw 0.72s cubic-bezier(0.22, 1, 0.36, 1) 0.05s forwards;
}

.smk-ring-dashed {
  opacity: 0;
  transform-origin: 60px 60px;
  animation: smk-ring-spin 0.85s cubic-bezier(0.22, 1, 0.36, 1) 0.18s forwards;
}

.smk-meridian {
  stroke-dashoffset: 220;
  opacity: 0.45;
  animation: smk-stroke-draw 0.68s cubic-bezier(0.22, 1, 0.36, 1) 0.2s forwards;
}

.smk-axis {
  stroke-dashoffset: 90;
  opacity: 0.4;
  animation: smk-stroke-draw 0.52s cubic-bezier(0.22, 1, 0.36, 1) 0.28s forwards;
}

.smk-ticks {
  opacity: 0;
  animation: smk-fade-in 0.4s ease 0.32s forwards;
}

.smk-needle {
  transform-origin: 60px 60px;
  opacity: 0;
  transform: scale(0.55) rotate(-52deg);
  animation: smk-needle-lock 0.78s cubic-bezier(0.22, 1, 0.36, 1) 0.22s forwards;
}

.smk-splash-brand {
  text-align: center;
  opacity: 0;
  transform: translateY(10px);
  animation: smk-rise-in 0.56s cubic-bezier(0.22, 1, 0.36, 1) 0.36s forwards;
}

.smk-splash-title {
  font-size: 24px;
  font-weight: 700;
  letter-spacing: 0.1em;
  color: var(--smk-text);
  line-height: 1.3;
}

.smk-splash-sub {
  margin-top: 5px;
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.28em;
  color: var(--smk-accent);
}

.smk-splash-footer {
  width: 248px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 4px;
  opacity: 0;
  transform: translateY(8px);
  animation: smk-rise-in 0.5s cubic-bezier(0.22, 1, 0.36, 1) 0.5s forwards;
}

.smk-splash-bar-track {
  width: 100%;
  height: 3px;
  border-radius: 999px;
  background: var(--smk-border-strong);
  overflow: hidden;
}

.smk-splash-bar-fill {
  height: 100%;
  border-radius: 999px;
  background: var(--smk-accent);
  transition: width 0.18s ease-out;
}

.smk-splash-meta {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 11px;
  color: var(--smk-text-3);
}

.smk-splash-status {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.smk-splash-ver {
  flex-shrink: 0;
  opacity: 0.8;
}

.smk-splash-corner {
  position: absolute;
  bottom: 18px;
  left: 50%;
  transform: translateX(-50%);
  font-size: 10px;
  letter-spacing: 0.2em;
  color: var(--smk-text-3);
  opacity: 0;
  animation: smk-fade-in 0.5s ease 0.65s forwards;
}

@keyframes smk-stroke-draw {
  to {
    stroke-dashoffset: 0;
  }
}

@keyframes smk-ring-spin {
  from {
    opacity: 0;
    transform: rotate(-35deg) scale(0.92);
  }
  to {
    opacity: 0.55;
    transform: rotate(0deg) scale(1);
  }
}

@keyframes smk-needle-lock {
  0% {
    opacity: 0;
    transform: scale(0.55) rotate(-52deg);
  }
  70% {
    opacity: 1;
    transform: scale(1.04) rotate(5deg);
  }
  100% {
    opacity: 1;
    transform: scale(1) rotate(0deg);
  }
}

@keyframes smk-ripple {
  0% {
    opacity: 0.55;
    transform: scale(0.92);
  }
  100% {
    opacity: 0;
    transform: scale(1.65);
  }
}

@keyframes smk-rise-in {
  to {
    opacity: 1;
    transform: translateY(0);
  }
}

@keyframes smk-fade-in {
  to {
    opacity: 0.72;
  }
}

@keyframes smk-glow-in {
  from {
    opacity: 0;
    transform: scale(0.75);
  }
  to {
    opacity: 1;
    transform: scale(1);
  }
}

@keyframes smk-grid-drift {
  from {
    opacity: 0;
    transform: scale(1.06);
  }
  to {
    opacity: 1;
    transform: scale(1);
  }
}

@media (prefers-reduced-motion: reduce) {
  .smk-splash,
  .smk-splash-grid,
  .smk-splash-glow,
  .smk-splash-ripple,
  .smk-ring-outer,
  .smk-ring-dashed,
  .smk-meridian,
  .smk-axis,
  .smk-ticks,
  .smk-needle,
  .smk-splash-brand,
  .smk-splash-footer,
  .smk-splash-corner {
    animation-duration: 0.01ms !important;
    animation-delay: 0ms !important;
    transition-duration: 0.15s !important;
  }
}
</style>
