// 模组要做没法撤销的事时，由应用问用户的那个窗口。一次只问一件，后来的排队
import { computed, ref } from 'vue'
import { declined } from '@/modules/mods/failure'

export interface ModQuestion {
  modId: string
  modName: string
  title: string
  /** 应用写的说明，可以有好几行 */
  message: string
  /** 同意的那个按钮上的字 */
  confirm: string
}

interface Waiting extends ModQuestion {
  key: number
  answer: (agreed: boolean) => void
}

const waiting = ref<Waiting[]>([])
let keys = 0

/** 正在问的那一件 */
export const askedQuestion = computed(() => waiting.value[0] ?? null)

export function askModQuestion(question: ModQuestion, signal: AbortSignal): Promise<boolean> {
  if (signal.aborted) return Promise.resolve(false)
  return new Promise((resolve) => {
    const key = ++keys
    const answer = (agreed: boolean) => {
      waiting.value = waiting.value.filter(item => item.key !== key)
      resolve(agreed)
    }
    // 模组不再等了，窗口也收走
    signal.addEventListener('abort', () => answer(false), { once: true })
    waiting.value = [...waiting.value, { ...question, key, answer }]
  })
}

export const answerModQuestion = (agreed: boolean): void => askedQuestion.value?.answer(agreed)

/** 用户没有同意时抛出 */
export async function needAgreement(question: ModQuestion, signal: AbortSignal): Promise<void> {
  if (!await askModQuestion(question, signal)) throw declined()
}
