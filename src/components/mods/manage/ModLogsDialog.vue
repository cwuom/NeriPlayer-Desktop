<script setup lang="ts">
// 模组的运行记录。开着的时候每两秒看一次有没有新的
import { onBeforeUnmount, ref, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import M3Dialog from '@/components/ui/M3Dialog.vue'
import { clearModLogs, modLogs } from '@/modules/mods/api'
import { logLine } from '@/modules/mods/manage/logText'
import type { ModLogLine } from '@/modules/mods/types'
import { useModManageStore } from '@/stores/mods/manage'
import { useToastStore } from '@/stores/toast'
import { writeClipboardText } from '@/utils/clipboard'

const POLL_MS = 2_000

const open = defineModel<boolean>({ required: true })
const props = defineProps<{ modId: string, name: string }>()
const { t } = useI18n()
const manage = useModManageStore()
const toast = useToastStore()

const lines = shallowRef<ModLogLine[]>([])
const failed = ref(false)
let timer: ReturnType<typeof setInterval> | undefined

/** 读不到时只说一次，不会每两秒弹一条 */
async function read() {
  try {
    lines.value = await modLogs(props.modId)
    failed.value = false
  } catch (error) {
    if (!failed.value) manage.tellFailure(error)
    failed.value = true
  }
}

const stop = () => clearInterval(timer)
watch(open, (shown) => {
  stop()
  if (!shown) return
  void read()
  timer = setInterval(() => void read(), POLL_MS)
})
onBeforeUnmount(stop)

async function copy() {
  const copied = await manage.attempt(() => writeClipboardText(lines.value.map(logLine).join('\n')))
  if (copied) toast.success(t('mods.copied'))
}

async function clear() {
  if (await manage.attempt(() => clearModLogs(props.modId))) await read()
}
</script>

<template>
  <M3Dialog v-model:open="open" :title="`${t('mods.logs')} · ${name}`" icon="receipt_long">
    <div class="mod-logs mod-wide-dialog">
      <p v-if="!lines.length">{{ t('mods.logs_empty') }}</p>
      <div v-for="line in lines" :key="line.sequence" class="line" :class="line.level">{{ logLine(line) }}</div>
    </div>
    <template #actions="{ close }">
      <button type="button" class="m3-btn tonal" :disabled="!lines.length" :class="{ disabled: !lines.length }" @click="clear">{{ t('mods.logs_clear') }}</button>
      <button type="button" class="m3-btn tonal" :disabled="!lines.length" :class="{ disabled: !lines.length }" @click="copy">{{ t('mods.logs_copy') }}</button>
      <button type="button" class="m3-btn filled" @click="close">{{ t('common.close') }}</button>
    </template>
  </M3Dialog>
</template>

<style scoped>
.mod-logs { min-height: 120px; white-space: normal; }
.mod-logs p { margin: 0; }

.line {
  padding: 2px 0;
  font-family: var(--font-mono);
  font-size: var(--fs-11);
  line-height: 1.55;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.line.e { color: var(--md-error); }
.line.w { color: var(--md-on-surface); font-weight: 600; }
</style>

<style>
/* 日志和源码要宽一些。不认识 :has 的旧系统上用平常的宽度 */
.m3-dialog:has(.mod-wide-dialog) { width: 760px; }
</style>
