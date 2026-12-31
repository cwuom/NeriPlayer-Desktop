<script setup lang="ts">
import { computed, nextTick, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import GlidePill from '@/components/ui/GlidePill.vue'
import type { SettingsNavGroup, SettingsNavItem, SettingsSectionId } from './useSettingsSections'
import type { SettingsSearchResult } from './useSettingsSearch'
import { isImeKey } from '@/modules/shortcuts/imeKey'

// 设置页左列：搜索框、搜索结果与分区导航。状态归设置页所有，这里只负责呈现和键盘交互
const props = defineProps<{
  settingsSearchResults: SettingsSearchResult[]
  settingsNavGroups: SettingsNavGroup[]
  activeSettingsSection: SettingsSectionId
}>()
const emit = defineEmits<{
  select: [id: SettingsSectionId]
  openResult: [result: SettingsSearchResult | undefined]
}>()
const settingsQuery = defineModel<string>('settingsQuery', { required: true })

const { t } = useI18n()
const settingsSearchInput = ref<HTMLInputElement | null>(null)
const resultsRef = ref<HTMLElement | null>(null)

// 从别处直接打开靠后的分区时，左栏也要跟着滚到那一项
const navRef = ref<HTMLElement | null>(null)
const revealActive = () => navRef.value?.querySelector('[aria-current]')?.scrollIntoView({ block: 'nearest' })
watch(() => props.activeSettingsSection, () => void nextTick(revealActive))
onMounted(revealActive)

const sectionItems = computed(() => new Map<SettingsSectionId, SettingsNavItem>(
  props.settingsNavGroups.flatMap(group => group.items).map(item => [item.id, item]),
))

// 方向键在结果里移动，回车打开选中的那一条；输入变化后回到第一条
const selectedResult = ref(0)
watch(settingsQuery, () => { selectedResult.value = 0 })

function moveSelection(step: number) {
  const count = props.settingsSearchResults.length
  if (!count) return
  selectedResult.value = (selectedResult.value + step + count) % count
  void nextTick(() => resultsRef.value?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }))
}

function onSettingsSearchKeydown(event: KeyboardEvent) {
  // 输入法选词时的回车和方向键不归搜索框管
  if (isImeKey(event)) return
  if (event.key === 'Enter') {
    event.preventDefault()
    emit('openResult', props.settingsSearchResults[selectedResult.value])
  } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
    event.preventDefault()
    moveSelection(event.key === 'ArrowDown' ? 1 : -1)
  } else if (event.key === 'Escape' && settingsQuery.value) {
    event.preventDefault()
    event.stopPropagation()
    settingsQuery.value = ''
  }
}

/** 标题里和输入一致的那一段单独标出来；靠拼音或同义词命中时没有这一段 */
function titleParts(title: string): [string, string, string] {
  const query = settingsQuery.value.trim()
  const at = query ? title.toLocaleLowerCase().indexOf(query.toLocaleLowerCase()) : -1
  if (at < 0) return [title, '', '']
  return [title.slice(0, at), title.slice(at, at + query.length), title.slice(at + query.length)]
}
</script>

<template>
  <aside class="settings-sidebar">
    <h1 class="page-title">{{ t('settings.title') }}</h1>
    <label class="settings-search">
      <span class="material-symbols-rounded" aria-hidden="true">search</span>
      <input
        ref="settingsSearchInput"
        v-model="settingsQuery"
        type="search"
        role="combobox"
        aria-controls="settings-search-results"
        :aria-expanded="!!settingsQuery.trim()"
        :aria-activedescendant="settingsQuery.trim() && settingsSearchResults.length ? `settings-result-${selectedResult}` : undefined"
        :placeholder="t('settings.search_hint')"
        :aria-label="t('settings.search_hint')"
        data-shortcut-search
        @keydown="onSettingsSearchKeydown"
      />
      <button
        v-if="settingsQuery"
        type="button"
        class="settings-search-clear"
        :aria-label="t('common.clear')"
        @click="settingsQuery = ''; settingsSearchInput?.focus()"
      >
        <span class="material-symbols-rounded">close</span>
      </button>
    </label>

    <div v-if="settingsQuery.trim()" id="settings-search-results" ref="resultsRef" class="settings-scroll" role="listbox" :aria-label="t('settings.search_hint')">
      <button
        v-for="(result, index) in settingsSearchResults"
        :id="`settings-result-${index}`"
        :key="result.key"
        type="button"
        role="option"
        tabindex="-1"
        class="settings-search-result"
        :class="{ selected: index === selectedResult }"
        :aria-selected="index === selectedResult"
        @pointermove="selectedResult = index"
        @click="emit('openResult', result)"
      >
        <span class="settings-nav-icon material-symbols-rounded">{{ sectionItems.get(result.section)?.icon ?? 'settings' }}</span>
        <span class="settings-result-copy">
          <strong>{{ titleParts(result.title)[0] }}<mark>{{ titleParts(result.title)[1] }}</mark>{{ titleParts(result.title)[2] }}</strong>
          <small>{{ result.isSection ? result.desc : sectionItems.get(result.section)?.label }}</small>
        </span>
      </button>
      <p v-if="!settingsSearchResults.length" class="settings-search-empty">{{ t('settings.search_empty') }}</p>
    </div>

    <nav v-else ref="navRef" class="settings-scroll settings-nav" :aria-label="t('settings.title')">
      <GlidePill />
      <GlidePill :follow="activeSettingsSection" />
      <div v-for="(group, groupIndex) in settingsNavGroups" :key="groupIndex" class="settings-nav-group" role="group" :aria-label="group.label">
        <div v-if="group.label" class="settings-nav-title" aria-hidden="true">{{ group.label }}</div>
        <button
          v-for="item in group.items"
          :key="item.id"
          class="settings-nav-item"
          :class="{ active: activeSettingsSection === item.id }"
          type="button"
          data-glide
          :data-glide-active="activeSettingsSection === item.id ? '' : undefined"
          :title="item.description"
          :aria-current="activeSettingsSection === item.id ? 'page' : undefined"
          @click="emit('select', item.id)"
        >
          <span class="settings-nav-icon material-symbols-rounded" :class="{ filled: activeSettingsSection === item.id }">{{ item.icon }}</span>
          <span class="settings-nav-label">{{ item.label }}</span>
        </button>
      </div>
    </nav>
  </aside>
</template>

<style scoped lang="scss">
/* 标题和搜索框固定，只有分区列表滚动，与右列头部固定的结构对称 */
.settings-sidebar {
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  padding-top: 18px;
}

.settings-scroll {
  position: relative;
  flex: 1;
  min-height: 0;
  padding-bottom: 28px;
  scroll-padding: 32px 0 40px;
  overflow: hidden auto;
  overscroll-behavior: contain;
  scrollbar-width: none;
  /* 滚到边缘时文字渐隐，不硬切 */
  mask-image: linear-gradient(to bottom, transparent, #000 8px, #000 calc(100% - 28px), transparent);

  &::-webkit-scrollbar { display: none; }
}

.settings-nav {
  --glide-radius: 10px;
  padding-top: 8px;
}

.settings-nav-group + .settings-nav-group { margin-top: 16px; }

.settings-nav-title {
  margin: 0 12px 4px;
  font-size: var(--fs-11);
  font-weight: 600;
  letter-spacing: 0.02em;
  color: var(--md-on-surface-variant);
  opacity: 0.8;
}

/* 底色由 GlidePill 画，这里只管文字和图标 */
.settings-nav-item {
  position: relative;
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  height: 36px;
  padding: 0 12px;
  border-radius: 10px;
  color: var(--md-on-surface);
  font-size: calc(13.5px * var(--text-scale));
  font-weight: 500;
  text-align: left;
  cursor: pointer;
  transition: color 160ms var(--ease-standard);

  &.active {
    color: var(--md-primary);
    font-weight: 650;
  }

  &:focus-visible {
    outline: 2px solid var(--md-primary);
    outline-offset: -2px;
  }
}

.settings-nav-icon {
  /* 图标字体没加载完时会先按文字排版，宽度写死免得横排时选中底色对错位置 */
  flex: 0 0 20px;
  overflow: hidden;
  font-size: 20px;
  color: var(--md-on-surface-variant);

  .active > & { color: inherit; }
}

.settings-nav-label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.settings-search {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
  height: 40px;
  margin: 0 0 6px;
  padding: 0 6px 0 12px;
  border: 1px solid transparent;
  border-radius: 12px;
  background: color-mix(in srgb, var(--md-surface-container-high) 82%, transparent);
  color: var(--md-on-surface-variant);
  transition: border-color 160ms var(--ease-standard), background 160ms var(--ease-standard);

  &:focus-within {
    border-color: var(--md-primary);
    background: var(--md-surface-container-high);
  }

  > .material-symbols-rounded { font-size: 20px; }

  input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: none;
    background: transparent;
    color: var(--md-on-surface);
    font: inherit;
    font-size: var(--fs-14);
    &::placeholder { color: var(--md-on-surface-variant); }
    &::-webkit-search-cancel-button { display: none; }
  }
}

.settings-search-clear {
  width: 28px;
  height: 28px;
  display: grid;
  place-items: center;
  border-radius: 50%;
  color: var(--md-on-surface-variant);
  .material-symbols-rounded { font-size: 18px; }
  &:hover { background: var(--md-surface-container-highest); color: var(--md-on-surface); }
}

.settings-search-result {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  min-height: 50px;
  padding: 7px 12px;
  border-radius: 10px;
  color: var(--md-on-surface);
  text-align: left;
  cursor: pointer;

  &:first-of-type { margin-top: 8px; }
  &.selected { background: color-mix(in srgb, var(--md-primary) 12%, transparent); }
  &.selected .settings-nav-icon { color: var(--md-primary); }
}

.settings-result-copy {
  min-width: 0;
  flex: 1;

  strong,
  small {
    display: block;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  strong {
    font-size: var(--fs-13);
    font-weight: 600;
    line-height: 1.3;
  }

  mark {
    background: none;
    color: var(--md-primary);
  }

  small {
    margin-top: 2px;
    color: var(--md-on-surface-variant);
    font-size: var(--fs-11);
    line-height: 1.35;
    white-space: nowrap;
  }
}

.settings-search-empty {
  padding: 24px 12px;
  text-align: center;
  font-size: var(--fs-13);
  color: var(--md-on-surface-variant);
}

.page-title {
  margin: 0 0 14px 2px;
  font-size: 28px;
  font-weight: 700;
  line-height: 1.2;
  letter-spacing: -0.5px;
}

@media (max-width: 760px) {
  .settings-sidebar {
    position: static;
    overflow: visible;
    padding: 0;
  }

  .page-title {
    font-size: 24px;
  }

  /* 单列时分区横着排，组名省掉 */
  .settings-nav {
    display: flex;
    flex: none;
    gap: 4px;
    padding: 0 0 8px;
    overflow: auto hidden;
    mask-image: none;
  }

  .settings-nav-group { display: contents; }
  .settings-nav-title { display: none; }

  .settings-nav-item {
    flex: none;
    width: auto;
  }
}
</style>
