<script setup lang="ts">
// 给模组音源的歌单起名字，新建和改名共用
import { nextTick, ref, useTemplateRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import M3Input from '@/components/ui/M3Input.vue'

const MAX_TITLE = 200
const MAX_ABOUT = 1_000

const props = defineProps<{
  heading: string
  title?: string
  /** 不给就不能改简介，新建时只要名字 */
  about?: string
}>()
const open = defineModel<boolean>('open', { required: true })
/** 做完以后由外面关掉，没做成时填的内容还在 */
const emit = defineEmits<{ save: [title: string, about: string] }>()
const { t } = useI18n()

const name = ref('')
const words = ref('')
const input = useTemplateRef<InstanceType<typeof M3Input>>('input')
watch(open, (shown) => {
  if (!shown) return
  name.value = props.title ?? ''
  words.value = props.about ?? ''
  void nextTick(() => input.value?.focus())
}, { immediate: true })

function save() {
  if (name.value.trim()) emit('save', name.value.trim(), words.value.trim())
}
</script>

<template>
  <M3Dialog v-model:open="open" :title="heading" icon="queue_music" :confirm-disabled="!name.trim()" @confirm="save">
    <div class="mod-playlist-fields">
      <M3Input ref="input" v-model="name" :label="t('mods.playlist_name')" :maxlength="MAX_TITLE" @enter="save" />
      <M3Input v-if="about !== undefined" v-model="words" :label="t('mods.playlist_about')" :maxlength="MAX_ABOUT" @enter="save" />
    </div>
  </M3Dialog>
</template>

<style scoped>
.mod-playlist-fields {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
</style>
