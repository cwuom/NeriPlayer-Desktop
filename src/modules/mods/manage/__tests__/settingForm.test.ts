import { describe, expect, it, vi } from 'vitest'
import type { ModSetting, ModSettings, ModSettingValue } from '../../types'
import { ModSettingsDraft, settingValue, sliderStep, sliderValue } from '../settingForm'

const settingOf = (over: Partial<ModSetting>): ModSetting =>
  ({ key: 'a', type: 'slider', title: 'A', description: '', options: [], min: 0, max: 1, step: 0.1, ...over })

function draftOf(load: () => Promise<ModSettings>, save: (key: string, value: ModSettingValue) => Promise<void>) {
  let shown: ModSettings = {}
  const draft = new ModSettingsDraft({ load, save }, (values) => { shown = values })
  return { draft, shown: () => shown }
}

function later<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: unknown) => void
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail })
  return { promise, resolve, reject }
}

describe('setting values', () => {
  it('rounds to the step without stray digits', () => {
    expect(sliderValue(settingOf({}), 0.30000001)).toBe(0.3)
    expect(sliderValue(settingOf({ min: 0.25, step: 0.5, max: 3 }), 1.3)).toBe(1.25)
    expect(sliderValue(settingOf({ max: 10, step: 1 }), 99)).toBe(10)
    expect(sliderValue(settingOf({ max: 1e-6, step: 1e-7 }), 3.04e-7)).toBe(3e-7)
  })

  it('stays fine without a step', () => {
    const free = settingOf({ step: 0, max: 0.01 })
    expect(sliderStep(free)).toBeCloseTo(1e-6)
    expect(sliderValue(free, 0.0012345678)).toBe(0.001235)
    expect(sliderStep(settingOf({ step: 0, max: 0 }))).toBe(1)
    expect(sliderValue(settingOf({ step: 0, max: 0 }), 5)).toBe(0)
    expect(sliderStep(settingOf({ step: 2 }))).toBe(2)
  })

  it('falls back to the default, and past values of another type', () => {
    expect(settingValue(settingOf({ default: 0.5 }), {})).toBe(0.5)
    expect(settingValue(settingOf({ min: 0.2 }), { a: 'old' })).toBe(0.2)
    expect(settingValue(settingOf({ type: 'switch', default: true }), {})).toBe(true)
    expect(settingValue(settingOf({ type: 'switch' }), { a: 'true' })).toBe(false)
    expect(settingValue(settingOf({ type: 'text' }), {})).toBe('')
    expect(settingValue(settingOf({ type: 'select' }), { a: 3 })).toBe('3')
  })
})

describe('changing settings', () => {
  it('shows a change at once and keeps it', async () => {
    const save = vi.fn(() => Promise.resolve())
    const { draft, shown } = draftOf(() => Promise.resolve({ a: 1, b: 2 }), save)
    await draft.load()
    const saving = draft.set('a', 5)
    expect(shown()).toEqual({ a: 5, b: 2 })
    await saving
    expect(save).toHaveBeenCalledWith('a', 5)
    expect(shown()).toEqual({ a: 5, b: 2 })
  })

  it('goes back to the last saved value when saving fails', async () => {
    let refuse = false
    const { draft, shown } = draftOf(() => Promise.resolve({ a: 1 }), () => (refuse ? Promise.reject(new Error('no')) : Promise.resolve()))
    await draft.load()
    await draft.set('a', 2)
    refuse = true
    await expect(draft.set('a', 3)).rejects.toThrow('no')
    await expect(draft.set('new', 3)).rejects.toThrow('no')
    expect(shown()).toEqual({ a: 2 })
  })

  it('does not undo a newer change when an older one fails', async () => {
    const first = later<void>()
    const saves = [first.promise, Promise.resolve()]
    const { draft, shown } = draftOf(() => Promise.resolve({ a: 1 }), () => saves.shift() ?? Promise.resolve())
    await draft.load()
    const older = draft.set('a', 2)
    await draft.set('a', 3)
    first.reject(new Error('no'))
    await expect(older).rejects.toThrow('no')
    expect(shown()).toEqual({ a: 3 })
  })

  it('does not let a late answer overwrite what is being changed', async () => {
    const loading = later<ModSettings>()
    const saving = later<void>()
    const { draft, shown } = draftOf(() => loading.promise, () => saving.promise)
    const loaded = draft.load()
    const saved = draft.set('a', 9)
    loading.resolve({ a: 1, b: 2 })
    await loaded
    expect(shown()).toEqual({ a: 9, b: 2 })
    saving.resolve()
    await saved
    expect(shown()).toEqual({ a: 9, b: 2 })
  })
})
