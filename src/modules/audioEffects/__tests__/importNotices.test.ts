import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import en from '@/i18n/en.json'
import ja from '@/i18n/ja.json'
import zhCN from '@/i18n/zh-CN.json'
import zhTW from '@/i18n/zh-TW.json'
import { importAudioEffects, importAutoEq } from '@/modules/audioEffects/model'

const HAN = /[\u4e00-\u9fff]/
const filter = (text = 'PK Fc 1000 Hz Gain 1 dB Q 1') => `Filter 1: ON ${text}`

function failure(run: () => unknown): unknown {
  try { run() } catch (error) { return error }
  throw new Error('must be refused')
}

describe('messages of a sound import', () => {
  it('names every warning instead of writing it in one language', () => {
    const { warnings } = importAutoEq([
      'Preamp: 1 dB', 'Preamp: -30 dB', 'Channel: L', filter('XYZ Fc 1000 Hz'), filter('PK Fc 30000 Hz Gain 30 dB Q 30'),
      ...Array.from({ length: 10 }, () => filter()),
    ].join('\n'))
    expect(warnings).toEqual([
      { code: 'preamp_repeated' },
      { code: 'clamped_preamp', params: { value: -24 } },
      { code: 'line_ignored', params: { line: 'Channel: L' } },
      { code: 'filter_unsupported', params: { type: 'XYZ' } },
      { code: 'clamped_frequency', params: { value: 20000 } },
      { code: 'clamped_gain', params: { value: 24 } },
      { code: 'clamped_q', params: { value: 20 } },
      { code: 'too_many_bands' },
    ])
    expect(importAutoEq('GraphicEQ: 20 30; 20000 30').warnings[0]).toEqual({ code: 'clamped_band', params: { frequency: 31.25, value: 12 } })
  })

  it.each([
    [() => importAutoEq(''), 'empty'],
    [() => importAutoEq('hello'), 'nothing_found'],
    [() => importAutoEq(filter('PK Fc 1000 Hz Q 1')), 'parameter_invalid'],
    [() => importAutoEq(`GraphicEQ: 20 1; 40 2\n${filter()}`), 'graphic_and_filters'],
    [() => importAudioEffects('not json'), 'json_invalid'],
    [() => importAudioEffects(''), 'empty'],
    [() => importAudioEffects('{"sound":{"bassDb":"3"}}'), 'number_invalid'],
    [() => importAudioEffects('{"version":9,"sound":{}}'), 'wrong_version'],
  ])('refuses with a code (%#)', (run, code) => {
    expect(failure(run)).toMatchObject({ notice: { code } })
  })

  it('has every code in every language and no fixed text left in the module', () => {
    const source = readFileSync(join(__dirname, '../model.ts'), 'utf8')
    const codes = Object.keys(en.dsp.import_notice)
    const used = new Set([...source.matchAll(/(?:refuse\(|code: |clampImported\([^\n]*?)'([a-z_]+)'/g)].map(match => match[1]))
    expect(codes.length).toBeGreaterThan(25)
    expect(codes.filter(code => !source.includes(`'${code}'`))).toEqual([])
    expect([...used].filter(code => !codes.includes(code))).toEqual([])
    for (const texts of [zhCN, zhTW, ja]) expect(Object.keys(texts.dsp.import_notice)).toEqual(codes)
    expect(Object.values(en.dsp.import_notice).filter(text => HAN.test(text))).toEqual([])
    expect([...source.matchAll(/(?:Error|warnings\.push)\((['`])(.*?)\1/g)].filter(match => HAN.test(match[2]))).toEqual([])
  })
})
