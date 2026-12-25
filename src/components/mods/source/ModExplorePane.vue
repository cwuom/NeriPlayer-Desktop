<script setup lang="ts">
// 探索页的一个模组标签：没有关键词时显示模组的推荐分区，输入后变成搜索结果
import { computed, onActivated, onDeactivated, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import ModTabPage from '@/components/mods/places/ModTabPage.vue'
import {
  countItems, countSections, joinItems, joinSections, NO_ITEMS, type ModItems, type ModPage, type ModSection,
} from '@/modules/mods/source/collections'
import { exploreSource } from '@/stores/mods/catalog'
import { searchEntry, type ModSourceEntry, type ModSourceTab } from '@/stores/mods/sources'
import ModItemsView from './ModItemsView.vue'
import ModListFooter from './ModListFooter.vue'
import ModLoginNotice from './ModLoginNotice.vue'
import ModSections from './ModSections.vue'
import { kindLook } from './modCards'
import { useModSuggestions } from './useModSuggestions'
import { usePagedContent } from './usePagedContent'

const props = defineProps<{
  tab: ModSourceTab
  query: string
  /** 从别处点进来时指定的来源和分类 */
  focus?: { entryId: string | null, kind: string | null } | null
}>()
const emit = defineEmits<{ search: [word: string] }>()
const { t } = useI18n()

interface Content { sections: ModSection[], items: ModItems }

const TYPING_MS = 300

const active = ref(true)
onActivated(() => { active.value = true })
onDeactivated(() => { active.value = false })

const entryId = ref<string | null>(null)
const kindId = ref<string | null>(null)
const tagId = ref<string | null>(null)
watch(() => props.focus, (focus) => {
  if (!focus) return
  entryId.value = focus.entryId ?? entryId.value
  kindId.value = focus.kind
}, { immediate: true })

const entry = computed<ModSourceEntry | null>(() =>
  props.tab.entries.find(item => item.id === entryId.value) ?? props.tab.entries[0] ?? null)
const words = computed(() => props.query.trim())
const searching = computed(() => !!words.value && !!entry.value?.searches)
/** 输入了关键词就看音源搜到的，自己不会搜的还是那一页 */
const page = computed(() => (searching.value ? null : props.tab.page))
const kind = computed(() => entry.value?.kinds.find(item => item.id === kindId.value) ?? entry.value?.kinds[0] ?? null)
/** 模组更新以后没有了的分类不再算数 */
const tag = computed(() => entry.value?.tags.find(item => item.id === tagId.value)?.id ?? null)

function requestKey(): string | null {
  const source = entry.value
  if (!source || page.value) return null
  if (searching.value) return `search|${source.id}|${source.owner}|${kind.value?.id ?? ''}|${words.value}`
  return source.explores ? `explore|${source.id}|${source.owner}|${tag.value ?? ''}` : null
}

async function load(number: number): Promise<ModPage<Content>> {
  const source = entry.value
  if (!source) return { value: { sections: [], items: NO_ITEMS }, hasMore: false }
  if (searching.value) {
    const { value, hasMore } = await searchEntry(source, words.value, number, kind.value)
    return { value: { sections: [], items: value }, hasMore }
  }
  const { value, hasMore } = await exploreSource(source.modId, tag.value, number)
  return { value: { sections: value, items: NO_ITEMS }, hasMore }
}

let lastWords = ''
/** 边输入边搜时等用户停手，换分类、换来源马上取 */
function delayMs(): number {
  const typed = searching.value && words.value !== lastWords
  lastWords = words.value
  return typed ? TYPING_MS : 0
}

const { value: content, loading, error, hasMore, more, retry, refresh } = usePagedContent<Content>({
  key: requestKey, load, delayMs,
  join: (old, next) => ({ sections: joinSections(old.sections, next.sections), items: joinItems(old.items, next.items) }),
  size: ({ sections, items }) => countSections(sections) + countItems(items),
})
const hasContent = computed(() => !!content.value && countSections(content.value.sections) + countItems(content.value.items) > 0)
/** 一个分类只给一种内容时整页就是它，竖着排开 */
const whole = computed(() => content.value?.sections.length === 1 && !content.value.sections[0].more && (hasMore.value || tag.value !== null))
const resetKey = computed(() => requestKey() ?? '')
const emptyText = computed(() => {
  if (searching.value) return t('player.no_results')
  return t(entry.value?.explores ? 'mods.browse_empty' : 'mods.browse_search_only')
})
const suggestions = useModSuggestions(() => (active.value ? entry.value : null), () => props.query)
</script>

<template>
  <div class="mod-explore">
    <ModTabPage v-if="page" :tab="page" />
    <template v-else-if="entry">
      <div v-if="tab.entries.length > 1" class="server-bar" role="group" :aria-label="tab.title">
        <button
          v-for="item in tab.entries"
          :key="item.id"
          type="button"
          class="server-chip"
          :class="{ active: item.id === entry.id }"
          :aria-pressed="item.id === entry.id"
          @click="entryId = item.id"
        >
          <span class="material-symbols-rounded">library_music</span><span>{{ item.name }}</span>
        </button>
      </div>
      <ModLoginNotice :entry="entry" />

      <div class="server-bar">
        <template v-if="searching">
          <template v-if="entry.kinds.length > 1">
            <button
              v-for="item in entry.kinds"
              :key="item.id"
              type="button"
              class="server-chip"
              :class="{ active: item.id === kind?.id }"
              :aria-pressed="item.id === kind?.id"
              @click="kindId = item.id"
            >
              <span class="material-symbols-rounded">{{ kindLook(item).icon }}</span><span>{{ item.title || t(kindLook(item).label) }}</span>
            </button>
          </template>
        </template>
        <template v-else>
          <button
            v-for="item in entry.tags"
            :key="item.id"
            type="button"
            class="server-chip mod-tag"
            :class="{ active: item.id === tag }"
            :aria-pressed="item.id === tag"
            @click="tagId = item.id === tag ? null : item.id"
          >
            <span>{{ item.title }}</span>
          </button>
        </template>
        <span class="server-bar-spacer" />
        <button
          v-if="requestKey() !== null"
          type="button"
          class="server-icon-btn"
          :disabled="loading"
          :title="t('server.refresh')"
          :aria-label="t('server.refresh')"
          @click="refresh"
        >
          <span class="material-symbols-rounded" :class="{ 'server-spin': loading }">{{ loading ? 'progress_activity' : 'refresh' }}</span>
        </button>
      </div>

      <div v-if="suggestions.length" class="mod-suggestions">
        <span class="material-symbols-rounded" aria-hidden="true">{{ words ? 'search' : 'local_fire_department' }}</span>
        <button v-for="word in suggestions" :key="word" type="button" class="mod-word" @click="emit('search', word)">{{ word }}</button>
      </div>

      <template v-if="content">
        <ModSections v-if="content.sections.length" :mod-id="entry.modId" :sections="content.sections" :reset-key="resetKey" :whole="whole" />
        <ModItemsView :items="content.items" :reset-key="resetKey" />
      </template>
      <ModListFooter
        :loading="loading"
        :error="error"
        :has-more="hasMore"
        :has-content="hasContent"
        :empty="emptyText"
        :empty-icon="searching ? 'search_off' : entry.explores ? 'library_music' : 'search'"
        @more="more"
        @retry="retry"
      />
    </template>
  </div>
</template>

<style scoped lang="scss">
@use '../../server/serverPane.scss' as pane;

@include pane.controls;

.mod-tag { padding: 0 14px; }

.mod-suggestions {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px 2px;
  margin: -4px 0 14px;
  color: var(--md-on-surface-variant);

  > .material-symbols-rounded { margin-right: 4px; font-size: 18px; }
}

.mod-word {
  max-width: 220px;
  padding: 4px 10px;
  overflow: hidden;
  border-radius: var(--radius-full);
  color: var(--md-on-surface-variant);
  font-size: var(--fs-13);
  text-overflow: ellipsis;
  white-space: nowrap;
  transition: background var(--duration-short), color var(--duration-short);

  &:hover { background: var(--state-hover); color: var(--md-on-surface); }
  &:focus-visible { outline: 2px solid var(--md-primary); outline-offset: 1px; }
}

@keyframes server-spin { to { transform: rotate(360deg); } }
.server-spin { animation: server-spin 1s linear infinite; }
</style>
