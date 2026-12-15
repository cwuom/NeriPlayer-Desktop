import { computed } from 'vue'
import { describe, expect, it } from 'vitest'
import { hasPageWork, runPageWork } from '../pageWork'

describe('page work', () => {
  it('stays marked until every overlapping operation has finished or failed', async () => {
    const busy = computed(hasPageWork)
    let finish!: (value: string) => void
    let fail!: (error: Error) => void
    expect(busy.value).toBe(false)
    const first = runPageWork(() => new Promise<string>(resolve => { finish = resolve }))
    const second = runPageWork(() => new Promise<void>((_, reject) => { fail = reject }))
    expect(busy.value).toBe(true)
    finish('done')
    await expect(first).resolves.toBe('done')
    expect(busy.value).toBe(true)
    fail(new Error('network'))
    await expect(second).rejects.toThrow('network')
    expect(busy.value).toBe(false)
  })

  it('does not stay marked when the operation throws before returning a promise', async () => {
    await expect(runPageWork(() => { throw new Error('sync') })).rejects.toThrow('sync')
    expect(hasPageWork()).toBe(false)
  })
})
