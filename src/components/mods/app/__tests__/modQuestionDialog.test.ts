// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { createApp, nextTick } from 'vue'
import { askedQuestion, askModQuestion, needAgreement } from '@/stores/mods/app/questions'
import ModQuestionDialog from '../ModQuestionDialog.vue'

vi.mock('vue-i18n', () => ({ useI18n: () => ({ t: (key: string, args: unknown[] = []) => [key, ...args].join(' ') }) }))
vi.mock('@/i18n', () => ({ default: { global: { t: (key: string) => key } } }))

const question = { modId: 'one', modName: 'One', title: 'Delete?', message: 'a\nb', confirm: 'Delete' }

describe('the question of the app', () => {
  beforeEach(() => { vi.useFakeTimers() })
  afterEach(() => { vi.useRealTimers(); document.body.innerHTML = '' })

  it('asks one thing at a time and takes no answer in the first moment', async () => {
    const app = createApp(ModQuestionDialog)
    app.mount(document.body.appendChild(document.createElement('div')))
    const first = askModQuestion(question, new AbortController().signal)
    const second = askModQuestion({ ...question, title: 'Again?' }, new AbortController().signal)
    await nextTick()
    const confirm = () => document.querySelector<HTMLButtonElement>('.m3-btn.filled')
    expect(document.body.textContent).toContain('One')
    confirm()?.click()
    expect(askedQuestion.value?.title).toBe('Delete?')
    vi.advanceTimersByTime(500)
    await nextTick()
    confirm()?.click()
    await expect(first).resolves.toBe(true)
    await nextTick()
    expect(askedQuestion.value?.title).toBe('Again?')
    document.querySelector<HTMLButtonElement>('.m3-btn.tonal')?.click()
    await expect(second).resolves.toBe(false)
    expect(askedQuestion.value).toBeNull()
    app.unmount()
  })

  it('goes away when the mod stops waiting', async () => {
    const stop = new AbortController()
    const answer = needAgreement(question, stop.signal)
    stop.abort()
    await expect(answer).rejects.toMatchObject({ code: 'declined' })
    expect(askedQuestion.value).toBeNull()
    await expect(askModQuestion(question, stop.signal)).resolves.toBe(false)
  })
})
