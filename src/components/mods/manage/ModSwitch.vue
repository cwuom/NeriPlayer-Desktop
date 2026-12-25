<script setup lang="ts">
// 一拨就动的开关。`apply` 没做成时退回原来的位置
import { ref, watch } from 'vue'

const props = defineProps<{
  checked: boolean
  label: string
  disabled?: boolean
  apply: (on: boolean) => Promise<boolean>
}>()

const shown = ref(props.checked)
watch(() => props.checked, (checked) => { shown.value = checked })

async function change(event: Event) {
  const input = event.target as HTMLInputElement
  const on = input.checked
  shown.value = on
  if (await props.apply(on)) return
  shown.value = props.checked
  input.checked = props.checked
}
</script>

<template>
  <label class="m3-switch">
    <input type="checkbox" role="switch" :checked="shown" :disabled="disabled" :aria-label="label" @change="change" />
    <span class="track"><span class="thumb" /></span>
  </label>
</template>
