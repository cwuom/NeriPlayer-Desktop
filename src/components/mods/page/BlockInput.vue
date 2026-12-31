<script setup lang="ts">
// 输入框和搜索框。停笔以后才告诉脚本；填密码的地方由应用写明会交给谁，模组改不掉
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import type { InputBlock } from '@/modules/mods/page/model'
import { usePageScene } from './scene'
import { isImeKey } from '@/modules/shortcuts/imeKey'

const props = defineProps<{ block: InputBlock }>()
const MAX_CHARS = 10_000
const { t } = useI18n()
const { page } = usePageScene()

const typed = ref(props.block.value ?? '')
const composing = ref(false)
// 脚本改过就换成它给的，正在用输入法拼字时不打断
watch(() => props.block.value, (value) => { if (!composing.value && value !== typed.value) typed.value = value ?? '' })

const searching = computed(() => props.block.kind === 'search')
const type = computed(() => ({ text: 'text', search: 'search', number: 'text', password: 'password', multiline: 'text' })[props.block.kind])
const note = computed(() => (props.block.kind === 'password' ? t('mods.page_password_note', [page.mod?.manifest.name ?? page.modId]) : ''))

function typing(event: Event) {
  typed.value = (event.target as HTMLInputElement).value
  if (!composing.value) page.type(props.block.key, typed.value)
}

function composed(event: Event) {
  composing.value = false
  typing(event)
}

function submit(event: KeyboardEvent) {
  if (isImeKey(event)) return
  event.preventDefault()
  page.submit(props.block.key, typed.value)
}

function clear() {
  typed.value = ''
  page.submit(props.block.key, '')
}
</script>

<template>
  <label class="page-input" :class="{ searching }">
    <span v-if="block.title && !searching" class="title">{{ block.title }}</span>
    <span class="field">
      <span v-if="searching" class="material-symbols-rounded" aria-hidden="true">search</span>
      <textarea
        v-if="block.kind === 'multiline'"
        :value="typed"
        rows="4"
        :placeholder="block.placeholder"
        :maxlength="MAX_CHARS"
        :aria-label="block.title || block.placeholder"
        @input="typing"
        @compositionstart="composing = true"
        @compositionend="composed"
      />
      <input
        v-else
        :type="type"
        :value="typed"
        :inputmode="block.kind === 'number' ? 'decimal' : undefined"
        :placeholder="block.placeholder"
        :maxlength="MAX_CHARS"
        :aria-label="block.title || block.placeholder"
        autocomplete="off"
        spellcheck="false"
        @input="typing"
        @compositionstart="composing = true"
        @compositionend="composed"
        @keydown.enter="submit"
      />
      <button v-if="searching && typed" type="button" class="clear" :aria-label="t('common.clear')" @click.prevent="clear">
        <span class="material-symbols-rounded">close</span>
      </button>
    </span>
    <span v-if="note" class="note">{{ note }}</span>
  </label>
</template>

<style scoped lang="scss">
.page-input { display: block; padding: 11px 16px; }
.searching { padding: 0; }
.title { display: block; margin-bottom: 6px; font-size: var(--fs-13); overflow-wrap: anywhere; }

.field {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 38px;
  padding: 0 12px;
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--md-on-surface) 6%, transparent);
  transition: box-shadow var(--duration-short);

  &:focus-within { box-shadow: 0 0 0 2px color-mix(in srgb, var(--md-primary) 60%, transparent); }
  .material-symbols-rounded { color: var(--page-ink-soft); font-size: 20px; }
}

.searching .field { min-height: 42px; border-radius: 21px; }

input, textarea {
  flex: 1;
  min-width: 0;
  padding: 8px 0;
  border: 0;
  outline: 0;
  background: transparent;
  color: var(--page-ink);
  font-family: inherit;
  font-size: var(--fs-14);
  line-height: 1.5;

  &::placeholder { color: var(--page-ink-soft); }
  &::-webkit-search-cancel-button { display: none; }
}

textarea { resize: vertical; }
.clear { display: grid; place-items: center; padding: 2px; border: 0; border-radius: 50%; background: none; cursor: pointer; }
.note { display: block; margin-top: 6px; color: var(--page-ink-soft); font-size: var(--fs-12); line-height: 1.5; }
</style>
