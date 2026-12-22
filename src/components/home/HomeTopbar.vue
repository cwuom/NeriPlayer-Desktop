<script setup lang="ts">
// 首页吸顶栏：搜索、刷新、调整栏目和通知
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { useRouter } from 'vue-router'
import HomeLayoutEditor from './HomeLayoutEditor.vue'
import HomeNotifications from './HomeNotifications.vue'
import HomePanel from './HomePanel.vue'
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
    <form class="home-search" role="search" @submit.prevent="submitSearch">
      <span class="material-symbols-rounded home-search-icon" aria-hidden="true">search</span>
      <input v-model="query" type="search" :placeholder="t('explore.search_placeholder')" :aria-label="t('explore.search_placeholder')" data-shortcut-search />
      <kbd v-if="!query && shortcutLabel" class="home-search-kbd" aria-hidden="true">{{ shortcutLabel }}</kbd>
      <button v-else type="submit" class="home-search-go" :aria-label="t('explore.title')">
        <span class="material-symbols-rounded">keyboard_return</span>
      </button>
    </form>
    <div class="topbar-actions">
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
  margin: calc(-1 * var(--titlebar-height, 48px)) calc(-1 * var(--home-gutter)) 0;
  padding: 0 calc(var(--home-gutter) + var(--window-controls-width, 0px)) 0 var(--home-gutter);
  /* 渐隐玻璃底由 global.scss 统一绘制 */
}

.home-search {
  position: relative;
  display: flex;
  align-items: center;
  flex: 1 1 auto;
  max-width: 420px;
  height: 32px;
  padding: 0 4px 0 9px;
  border-radius: var(--radius-sm);
  background: color-mix(in srgb, var(--md-on-surface) 5%, transparent);
  box-shadow: inset 0 0 0 1px var(--hairline);
  transition: background var(--duration-short), box-shadow var(--duration-short);

  &:hover { background: color-mix(in srgb, var(--md-on-surface) 8%, transparent); }
  &:focus-within {
    background: var(--md-surface-container-lowest);
    box-shadow: inset 0 0 0 1.5px var(--md-primary);
  }

  input {
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0 8px;
    background: transparent;
    color: var(--md-on-surface);
    font-size: var(--fs-13);
    border: 0;
    outline: 0;

    &::placeholder { color: var(--md-on-surface-variant); }
    &::-webkit-search-cancel-button { display: none; }
  }
}

.home-search-icon {
  font-size: 18px;
  color: var(--md-on-surface-variant);
}

.home-search-kbd {
  flex-shrink: 0;
  padding: 0 6px;
  margin-right: 3px;
  border-radius: var(--radius-xs);
  box-shadow: inset 0 0 0 1px var(--hairline);
  color: var(--md-on-surface-variant);
  font-family: var(--font-family);
  font-size: var(--fs-11);
  line-height: 20px;
}

.home-search-go {
  display: grid;
  place-items: center;
  flex: 0 0 26px;
  height: 24px;
  border-radius: var(--radius-xs);
  color: var(--md-primary);
  transition: background var(--duration-short);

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
  width: 32px;
  height: 32px;
  border-radius: var(--radius-sm);
  color: var(--md-on-surface-variant);
  transition: background var(--duration-short), color var(--duration-short);

  .material-symbols-rounded { font-size: 20px; }
  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  &:active { background: var(--state-pressed); }
  &[aria-expanded='true'] { background: var(--state-hover); color: var(--md-primary); }
  &:disabled { cursor: default; }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: -2px; }
}

.notif-badge {
  position: absolute;
  top: 0;
  right: 0;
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
