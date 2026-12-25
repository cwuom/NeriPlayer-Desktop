<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch, watchEffect } from 'vue'
import { useRouter, useRoute } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { useSettingsStore } from '@/stores/settings'
import {
  clampSidebarWidth, readPlaylistsFolded, readSidebarCollapsed, readSidebarWidth, SIDEBAR_AUTO_RAIL_WIDTH,
  SIDEBAR_DEFAULT_WIDTH, SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, writePlaylistsFolded, writeSidebarCollapsed, writeSidebarWidth,
} from '@/modules/layout/sidebar'
import { ensureRovingTabStop, moveRovingFocus, syncRovingTabStop } from '@/modules/layout/rovingFocus'
import SidebarPlaylists from './sidebar/SidebarPlaylists.vue'
import GlidePill from './ui/GlidePill.vue'
import ModSlotIcon from './mods/look/ModSlotIcon.vue'

const emit = defineEmits<{
  /** 布局已切到新宽度；from 是切换前画面上的宽度，过渡由 App 连同内容区、底栏一起播放。instant 时直接到位 */
  shift: [nav: HTMLElement, from: number, instant: boolean]
}>()

const router = useRouter()
const route = useRoute()
const { t } = useI18n()
const settings = useSettingsStore()

interface NavItem {
  path: string
  /** 路由 meta.section 或路由名，用来判定高亮 */
  match: string
  icon: string
  key: string
}

const primaryItems: NavItem[] = [
  { path: '/', match: 'home', icon: 'home', key: 'nav.home' },
  { path: '/explore', match: 'explore', icon: 'explore', key: 'nav.explore' },
  { path: '/library', match: 'library', icon: 'library_music', key: 'nav.library' },
]

const mineItems: NavItem[] = [
  { path: '/recent', match: 'recent', icon: 'history', key: 'nav.recent' },
  { path: '/downloads', match: 'downloads', icon: 'download', key: 'nav.downloads' },
  { path: '/stats', match: 'playback-stats', icon: 'insights', key: 'nav.stats' },
]

const footerItems = computed<NavItem[]>(() => {
  const items: NavItem[] = [{ path: '/settings', match: 'settings', icon: 'settings', key: 'nav.settings' }]
  if (settings.devModeEnabled) items.unshift({ path: '/debug', match: 'debug', icon: 'bug_report', key: 'settings.debug' })
  return items
})

// 「我的」分组下的页面同时属于音乐库板块：命中具体子页时只点亮子页，音乐库入口不再重复高亮
const mineNames = new Set(mineItems.map(item => item.match))
const playlistCurrent = ref(false)
const scrollRef = ref<HTMLElement | null>(null)
function isActive(item: NavItem): boolean {
  if (playlistCurrent.value) return false
  const name = String(route.name ?? '')
  if (mineNames.has(item.match)) return name === item.match
  if (mineNames.has(name)) return false
  return ((route.meta.section as string) ?? name) === item.match
}

/** 当前项的底色跟着它走；歌单晚一步加载出来时也要重新对齐。
 *  启动时路由还没解析，路径先是 `/`，解析成首页后路径不变、只有名字变，所以名字也要算进来 */
const glideKey = computed(() => `${String(route.name ?? '')}|${route.path}|${playlistCurrent.value}`)

const userCollapsed = ref(readSidebarCollapsed())
const viewportWidth = ref(window.innerWidth)
function onResize() { viewportWidth.value = window.innerWidth }
onMounted(() => window.addEventListener('resize', onResize, { passive: true }))
onBeforeUnmount(() => window.removeEventListener('resize', onResize))

// 窄窗口自动收成图标栏，让内容区保留足够宽度；宽窗口则尊重用户的折叠选择
const autoRail = computed(() => viewportWidth.value < SIDEBAR_AUTO_RAIL_WIDTH)
const collapsed = computed(() => autoRail.value || userCollapsed.value)

function toggleCollapsed() {
  userCollapsed.value = !userCollapsed.value
  writeSidebarCollapsed(userCollapsed.value)
}

const playlistsFolded = ref(readPlaylistsFolded())
function togglePlaylists() {
  playlistsFolded.value = !playlistsFolded.value
  writePlaylistsFolded(playlistsFolded.value)
}

// 拖动侧栏右边缘调宽度；内容区、播放条都跟着同一个变量走
const WIDTH_STEP = 12
const width = ref(readSidebarWidth())
const resizing = ref(false)
const navRef = ref<HTMLElement | null>(null)
function applyLayout() {
  const root = document.documentElement
  root.classList.toggle('sidebar-collapsed', collapsed.value)
  // 写 html 的行内变量会让全文档重算样式，收放时宽度没变就不碰
  const value = `${width.value}px`
  if (root.style.getPropertyValue('--sidebar-user-width') !== value) root.style.setProperty('--sidebar-user-width', value)
}
applyLayout()
// post：侧栏自己的类名已更新，与 html 上的改动合并成一次布局
watch([collapsed, width], () => {
  const nav = navRef.value
  const from = nav?.offsetWidth ?? 0
  applyLayout()
  // 拖动时宽度要跟手，不走过渡；但仍要通知，上一段没播完的动画才会取消，不会盖住拖出来的宽度
  if (nav) emit('shift', nav, from, resizing.value)
}, { flush: 'post' })
watchEffect(() => {
  document.documentElement.classList.toggle('sidebar-resizing', resizing.value)
})

function startResize(event: PointerEvent) {
  resizing.value = true
  ;(event.currentTarget as HTMLElement).setPointerCapture(event.pointerId)
}
function resize(event: PointerEvent) {
  // 侧栏贴着窗口左边，指针的横坐标就是宽度
  if (resizing.value) width.value = clampSidebarWidth(event.clientX)
}
function finishResize() {
  if (!resizing.value) return
  resizing.value = false
  writeSidebarWidth(width.value)
}
function setWidth(next: number) {
  width.value = clampSidebarWidth(next)
  writeSidebarWidth(width.value)
}
onBeforeUnmount(() => { resizing.value = false })

function go(item: NavItem) {
  if (route.path !== item.path) void router.push(item.path)
}
</script>

<template>
  <nav ref="navRef" class="side-nav" :class="{ collapsed }" :aria-label="t('nav.home')">
    <div ref="scrollRef" class="nav-scroll" @focusin="syncRovingTabStop" @keydown="moveRovingFocus($event, { axis: 'vertical' })">
      <GlidePill />
      <GlidePill :follow="glideKey" />
      <ul class="nav-group" role="list">
        <li v-for="item in primaryItems" :key="item.path">
          <a
            class="nav-item"
            data-rove
            data-glide
            :data-glide-active="isActive(item) ? '' : undefined"
            :class="{ active: isActive(item) }"
            :href="item.path"
            :title="collapsed ? t(item.key) : undefined"
            :aria-current="isActive(item) ? 'page' : undefined"
            @click.prevent="go(item)"
          >
            <ModSlotIcon class="nav-icon" :place="item.key" :selected="isActive(item)">
              <span class="material-symbols-rounded nav-icon" :class="{ filled: isActive(item) }">{{ item.icon }}</span>
            </ModSlotIcon>
            <span class="nav-label">{{ t(item.key) }}</span>
          </a>
        </li>
      </ul>

      <div class="nav-divider" aria-hidden="true" />
      <ul class="nav-group" role="list">
        <li v-for="item in mineItems" :key="item.path">
          <a
            class="nav-item"
            data-rove
            data-glide
            :data-glide-active="isActive(item) ? '' : undefined"
            :class="{ active: isActive(item) }"
            :href="item.path"
            :title="collapsed ? t(item.key) : undefined"
            :aria-current="isActive(item) ? 'page' : undefined"
            @click.prevent="go(item)"
          >
            <span class="material-symbols-rounded nav-icon" :class="{ filled: isActive(item) }">{{ item.icon }}</span>
            <span class="nav-label">{{ t(item.key) }}</span>
          </a>
        </li>
      </ul>

      <div class="nav-divider" aria-hidden="true" />
      <button
        type="button"
        class="nav-section-title"
        data-rove
        :class="{ folded: playlistsFolded }"
        :title="collapsed ? t('nav.section_playlists') : undefined"
        :aria-label="t('nav.section_playlists')"
        :aria-expanded="!playlistsFolded"
        @click="togglePlaylists"
      >
        <span v-if="!collapsed">{{ t('nav.section_playlists') }}</span>
        <span class="material-symbols-rounded" aria-hidden="true">expand_more</span>
      </button>
      <SidebarPlaylists
        v-model:current="playlistCurrent"
        :collapsed="collapsed"
        :folded="playlistsFolded"
        @listed="ensureRovingTabStop(scrollRef)"
      />
    </div>

    <ul class="nav-group nav-footer" role="list">
      <GlidePill />
      <GlidePill :follow="glideKey" />
      <li v-for="item in footerItems" :key="item.path">
        <a
          class="nav-item"
          data-glide
          :data-glide-active="isActive(item) ? '' : undefined"
          :class="{ active: isActive(item) }"
          :href="item.path"
          :title="collapsed ? t(item.key) : undefined"
          :aria-current="isActive(item) ? 'page' : undefined"
          @click.prevent="go(item)"
        >
          <ModSlotIcon class="nav-icon" :place="item.key" :selected="isActive(item)">
            <span class="material-symbols-rounded nav-icon" :class="{ filled: isActive(item) }">{{ item.icon }}</span>
          </ModSlotIcon>
          <span class="nav-label">{{ t(item.key) }}</span>
        </a>
      </li>
      <li v-if="!autoRail">
        <button
          class="nav-item nav-toggle"
          data-glide
          type="button"
          :title="t(collapsed ? 'nav.expand_sidebar' : 'nav.collapse_sidebar')"
          :aria-label="t(collapsed ? 'nav.expand_sidebar' : 'nav.collapse_sidebar')"
          :aria-expanded="!collapsed"
          @click="toggleCollapsed"
        >
          <span class="material-symbols-rounded nav-icon">{{ collapsed ? 'left_panel_open' : 'left_panel_close' }}</span>
          <span class="nav-label">{{ t('nav.collapse_sidebar') }}</span>
        </button>
      </li>
    </ul>

    <div
      v-if="!collapsed"
      class="nav-resizer"
      role="separator"
      aria-orientation="vertical"
      tabindex="0"
      :aria-label="t('nav.resize_sidebar')"
      :aria-valuenow="width"
      :aria-valuemin="SIDEBAR_MIN_WIDTH"
      :aria-valuemax="SIDEBAR_MAX_WIDTH"
      @pointerdown.prevent="startResize"
      @pointermove="resize"
      @pointerup="finishResize"
      @pointercancel="finishResize"
      @dblclick="setWidth(SIDEBAR_DEFAULT_WIDTH)"
      @keydown.left.stop.prevent="setWidth(width - WIDTH_STEP)"
      @keydown.right.stop.prevent="setWidth(width + WIDTH_STEP)"
    />
  </nav>
</template>

<style scoped lang="scss">
.side-nav {
  --glide-radius: 12px;
  /* 脱离文档流：内容区用外边距让位，侧栏的宽度动画不会带着整页逐帧重排。
     宽度过渡由 modules/layout/sidebarMotion 播放，与内容区的平移同步 */
  position: absolute;
  top: 0;
  left: 0;
  width: var(--sidebar-width, 228px);
  height: 100%;
  display: flex;
  flex-direction: column;
  /* 侧栏从窗口顶边开始，顶栏品牌与窗口按钮叠在它上面 */
  padding: calc(var(--titlebar-height, 36px) + 4px) 10px 10px;
  background: var(--clean-sidebar, var(--md-surface-container));
  border-right: 1px solid var(--hairline);
}

.nav-scroll {
  position: relative;
  flex: 1;
  min-height: 0;
  padding-bottom: 12px;
  overflow-y: auto;
  overflow-x: hidden;
  scrollbar-width: none;
  &::-webkit-scrollbar { display: none; }
}

.nav-group {
  position: relative;
  list-style: none;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.nav-footer { padding-top: 8px; }

.nav-section-title {
  display: flex;
  align-items: center;
  justify-content: space-between;
  width: 100%;
  height: 26px;
  margin: -4px 0 2px;
  padding: 0 8px 0 12px;
  border-radius: 8px;
  font-size: var(--fs-11);
  font-weight: 600;
  letter-spacing: 0.02em;
  color: var(--md-on-surface-variant);
  white-space: nowrap;
  cursor: pointer;
  transition: color 180ms ease-out;

  .material-symbols-rounded {
    font-size: 18px;
    opacity: 0.7;
    transition: transform 220ms var(--ease-standard);
  }

  &.folded .material-symbols-rounded { transform: rotate(-90deg); }
  &:hover { color: var(--md-on-surface); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }

  .collapsed & { justify-content: center; padding: 0; }
}

.nav-divider {
  height: 1px;
  margin: 12px;
  background: var(--hairline);
}

/* 底色由 GlidePill 画，这里只管文字和图标 */
.nav-item {
  position: relative;
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  height: 38px;
  padding: 0 12px;
  border-radius: 12px;
  color: var(--md-on-surface-variant);
  font-size: calc(13.5px * var(--text-scale));
  font-weight: 550;
  text-align: left;
  white-space: nowrap;
  cursor: pointer;
  transition: color 180ms ease-out, padding 260ms var(--ease-emphasized);

  .collapsed & {
    height: 42px;
    /* 图标居中：44px = 侧栏左右内边距 20 + 边框 1 + 图标 23。
       用内边距而不是 justify-content，图标直接移过去，不会先跳到旧宽度的中间 */
    padding: 0 calc((var(--sidebar-width) - 44px) / 2);
  }

  &:hover { color: var(--md-on-surface); }
  &:active .nav-icon { transform: scale(0.86); }
  &.active {
    color: var(--md-primary);
    font-weight: 650;
  }

  &:focus-visible {
    outline: 2px solid var(--md-primary);
    outline-offset: -2px;
  }
}

.nav-icon {
  font-size: 20px;
  flex-shrink: 0;
  transition: transform 280ms var(--spring-pop);

  .collapsed & { font-size: 23px; }
}

.nav-label {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  transition: opacity 180ms var(--ease-standard);

  .collapsed & {
    opacity: 0;
    pointer-events: none;
  }
}

.nav-resizer {
  position: absolute;
  top: 0;
  right: -4px;
  bottom: 0;
  z-index: 3;
  width: 7px;
  cursor: col-resize;
  touch-action: none;
  outline: none;

  &::after {
    content: '';
    position: absolute;
    inset: 0 2px 0 3px;
    background: var(--md-primary);
    opacity: 0;
    transition: opacity var(--duration-short) var(--ease-standard) 80ms;
  }

  &:hover::after,
  &:focus-visible::after { opacity: 0.6; }
}

:global(html.sidebar-resizing #app) { cursor: col-resize; }

@media (prefers-reduced-motion: reduce) {
  .nav-item, .nav-label, .nav-section-title .material-symbols-rounded { transition: none; }
}
</style>
