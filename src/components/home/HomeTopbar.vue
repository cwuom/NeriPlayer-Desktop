<script setup lang="ts">
// 首页吸顶栏：搜索、刷新、调整栏目和通知
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import HomeLayoutEditor from './HomeLayoutEditor.vue'
import HomeNotifications from './HomeNotifications.vue'
import HomePanel from './HomePanel.vue'
import ModSlotIcon from '@/components/mods/look/ModSlotIcon.vue'
import ModBarButtons from '@/components/mods/places/ModBarButtons.vue'
import { comboLabelParts, effectiveShortcuts } from '@/modules/shortcuts/bindings'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'

defineProps<{ refreshing: boolean }>()
const emit = defineEmits<{ refresh: [] }>()
/** 「调整栏目」面板；首页栏目全隐藏时的提示也能打开它 */
const customizing = defineModel<boolean>('customizing', { required: true })

const router = useRouter()
const settings = useSettingsStore()
const toast = useToastStore()
const { t } = useI18n()

const query = ref('')
// 搜索框里提示当前实际绑定的快捷键（默认 Ctrl/⌘+F，可在设置里改）
const shortcutLabel = computed(() => {
  const combo = effectiveShortcuts(settings.shortcutBindings, 'local').search
  return combo ? comboLabelParts(combo).join(' ') : ''
})

function submitSearch() {
  const q = query.value.trim()
  if (!q) return
  void router.push({
    name: 'explore',
    query: { q, platform: settings.internationalizationEnabled ? 'youtube' : 'netease' },
  })
}

const showNotifications = ref(false)

function openNotifications() {
  showNotifications.value = true
  toast.markAllRead()
}
</script>

<template>
  <header class="home-topbar" data-tauri-drag-region>
    <ModSlotIcon class="home-decoration" place="home.title" aria-hidden="true" />
    <form class="home-search" role="search" @submit.prevent="submitSearch">
      <span class="material-symbols-rounded home-search-icon" aria-hidden="true">search</span>
      <input v-model="query" type="search" :placeholder="t('explore.search_placeholder')" :aria-label="t('explore.search_placeholder')" data-shortcut-search />
      <kbd v-if="!query && shortcutLabel" class="home-search-kbd" aria-hidden="true">{{ shortcutLabel }}</kbd>
      <button v-else type="submit" class="home-search-go" :aria-label="t('explore.title')">
        <span class="material-symbols-rounded">keyboard_return</span>
      </button>
    </form>
    <div class="topbar-actions">
      <ModBarButtons place="home.top" />
      <button class="header-action" :aria-label="t('home.refresh')" :title="t('home.refresh')" :disabled="refreshing" @click="emit('refresh')">
        <span class="material-symbols-rounded" :class="{ spinning: refreshing }">refresh</span>
      </button>
      <button class="header-action" :aria-label="t('home.customize')" :title="t('home.customize')" :aria-expanded="customizing" @click="customizing = true">
        <span class="material-symbols-rounded">tune</span>
      </button>
      <button class="header-action" :aria-label="t('home.notifications')" :title="t('home.notifications')" :aria-expanded="showNotifications" @click="openNotifications">
        <span class="material-symbols-rounded">notifications</span>
        <span v-if="toast.unreadCount > 0" class="notif-badge">{{ toast.unreadCount > 99 ? '99+' : toast.unreadCount }}</span>
      </button>
    </div>
    <HomeNotifications v-model:open="showNotifications" />
    <HomePanel v-model:open="customizing" :title="t('home.customize')"><HomeLayoutEditor /></HomePanel>
  </header>
</template>

<style scoped lang="scss">
.home-topbar {
  position: sticky;
  /* 滚动容器 .content 的顶部 padding 就是顶栏这一行，sticky 以 padding 内沿为基准，需上移一行 */
  top: calc(-1 * var(--titlebar-height, 48px));
  z-index: 5;
  display: flex;
  align-items: center;
  gap: 12px;
  /* 占用窗口顶栏这一行：与红绿灯 / 窗口按钮同一中线，右侧给 Windows 窗口按钮让位 */
  height: var(--titlebar-height, 48px);
  /* 超宽窗口里正文居中限宽，玻璃底仍铺满整行，搜索框和正文左缘对齐 */
  --topbar-inset: calc(var(--home-gutter) + 50cqi - 50%);
  /* 旧版 WebKit 没有容器单位：按正文没有限宽处理 */
  @supports not (width: 1cqi) { --topbar-inset: var(--home-gutter); }
  margin: calc(-1 * var(--titlebar-height, 48px)) calc(-1 * var(--topbar-inset)) 0;
  padding: 0 max(var(--topbar-inset), calc(var(--home-gutter) + var(--window-controls-width, 0px))) 0 var(--topbar-inset);
  /* 渐隐玻璃底由 global.scss 统一绘制 */
}

.home-decoration { flex: none; font-size: 24px; }

.home-search {
  position: relative;
  display: flex;
  align-items: center;
  flex: 1 1 auto;
  max-width: 420px;
  height: 36px;
  padding: 0 5px 0 13px;
  border-radius: 18px;
  background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
  transition: max-width 420ms var(--spring-soft), background 200ms ease-out, box-shadow 200ms ease-out;

  &:hover { background: color-mix(in srgb, var(--md-on-surface) 9%, transparent); }
  /* 输入时往右多展开一点 */
  &:focus-within {
    max-width: 500px;
    background: var(--md-surface-container-lowest);
    box-shadow: 0 0 0 2px color-mix(in srgb, var(--md-primary) 55%, transparent), 0 6px 20px rgb(0 0 0 / 0.08);
    .home-search-icon { color: var(--md-primary); }
  }

  input {
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0 9px;
    background: transparent;
    color: var(--md-on-surface);
    font-family: inherit;
    font-size: var(--fs-13);
    border: 0;
    outline: 0;

    &::placeholder { color: var(--md-on-surface-variant); }
    &::-webkit-search-cancel-button { display: none; }
  }
}

.home-search-icon {
  font-size: 19px;
  color: var(--md-on-surface-variant);
  transition: color 200ms ease-out;
}

.home-search-kbd {
  flex-shrink: 0;
  padding: 0 8px;
  margin-right: 4px;
  border-radius: 10px;
  background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
  color: var(--md-on-surface-variant);
  font-family: var(--font-family);
  font-size: var(--fs-11);
  line-height: 20px;
}

.home-search-go {
  display: grid;
  place-items: center;
  flex: 0 0 28px;
  height: 28px;
  border-radius: 50%;
  color: var(--md-primary);
  transition: background 150ms ease-out;

  .material-symbols-rounded { font-size: 18px; }
  &:hover { background: var(--state-hover); }
}

.topbar-actions {
  display: flex;
  gap: 2px;
  margin-left: auto;
}

.header-action {
  position: relative;
  display: grid;
  place-items: center;
  width: 36px;
  height: 36px;
  border-radius: 50%;
  color: var(--md-on-surface-variant);
  transition: background 150ms ease-out, color 150ms ease-out, transform 260ms var(--spring-pop);

  .material-symbols-rounded { font-size: 20px; }
  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  &:active { transform: scale(0.88); }
  &[aria-expanded='true'] { background: color-mix(in srgb, var(--md-primary) 14%, transparent); color: var(--md-primary); }
  &:disabled { cursor: default; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.notif-badge {
  position: absolute;
  top: 2px;
  right: 2px;
  display: grid;
  place-items: center;
  min-width: 15px;
  height: 15px;
  padding: 0 4px;
  border-radius: 8px;
  background: var(--md-error);
  color: var(--md-on-error);
  font-size: var(--fs-10);
  font-weight: 700;
  box-shadow: 0 0 0 2px var(--md-background);
  pointer-events: none;
}

.spinning { animation: spin 1s linear infinite; }
@keyframes spin { to { transform: rotate(360deg); } }
@media (prefers-reduced-motion: reduce) { .spinning { animation: none; } }
</style>
