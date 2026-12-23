import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'
import { inlineServerImports } from './server-module-loader.mjs'

const source = inlineServerImports(await readFile(new URL('../src/modules/playback/playbackFailure.ts', import.meta.url), 'utf8'))
const compiled = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
}).outputText
const {
  PLAYBACK_FAILURE_REASONS,
  PLAYBACK_REFRESH_COOLDOWN_MS,
  playbackFailureMessageKey,
  poTokenUnavailableCode,
  retrySongUrlResolution,
  shouldThrottlePlaybackRefresh,
} = await import(`data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`)

const failure = (message = 'boom', retryable = true) => ({ type: 'failure', message, retryable })
const delays = []
const delay = async ms => { delays.push(ms) }

// 失败最多再试 5 次，间隔 250ms × 次数
let attempts = 0
const exhausted = await retrySongUrlResolution(async () => { attempts++; return failure() }, { delay })
assert.equal(exhausted.type, 'failure')
assert.equal(attempts, 6)
assert.deepEqual(delays, [250, 500, 750, 1000, 1250])

// 成功、登录、等待权威流、不可重试与被取代的失败都立即返回
for (const result of [
  { type: 'success', url: 'https://audio.example/a.mp3' },
  { type: 'requires_login' },
  { type: 'waiting_for_authoritative_stream' },
  failure('restricted', false),
  failure('Audio error: Playback request superseded'),
  failure('Playback source song identity mismatch'),
]) {
  let calls = 0
  await retrySongUrlResolution(async () => { calls++; return result }, { delay })
  assert.equal(calls, 1, JSON.stringify(result))
}

// 请求作废后不再继续重试
let cancelled = 0
let active = true
await retrySongUrlResolution(async () => { cancelled++; active = false; return failure() }, { delay, shouldContinue: () => active })
assert.equal(cancelled, 1)

// 重试预算跟着失败类别走（对齐 Android SongUrlFailureKind）：瞬时 5 次、答复无地址 1 次、明确拒绝 0 次
const kinded = (failureKind, retryable = true) => ({ ...failure(failureKind), failureKind, retryable })
async function attemptsFor(results, options = {}) {
  const queue = [...results]
  const waits = []
  let calls = 0
  await retrySongUrlResolution(async () => {
    calls++
    return queue.length > 1 ? queue.shift() : queue[0]
  }, { delay: async ms => { waits.push(ms) }, ...options })
  return { calls, waits }
}
assert.deepEqual(await attemptsFor([kinded('transient')]), { calls: 6, waits: [250, 500, 750, 1000, 1250] })
assert.deepEqual(await attemptsFor([kinded('unconfirmed')]), { calls: 2, waits: [250] })
assert.deepEqual(await attemptsFor([kinded('definitive', false)]), { calls: 1, waits: [] })
assert.deepEqual(await attemptsFor([kinded('definitive')]), { calls: 1, waits: [] }, '类别优先于 retryable')
// 先瞬时失败、再答复无地址：按最后一轮的类别收紧，不再按瞬时失败试满 5 次
assert.deepEqual(await attemptsFor([kinded('transient'), kinded('unconfirmed')]), { calls: 2, waits: [250] })
assert.deepEqual(await attemptsFor([kinded('transient'), kinded('transient'), kinded('unconfirmed')]), { calls: 3, waits: [250, 500] })

// 更小的总预算（预取只给 1 次）同样封顶每种类别
assert.deepEqual(await attemptsFor([failure()], { retryCount: 1 }), { calls: 2, waits: [250] })
assert.deepEqual(await attemptsFor([kinded('unconfirmed')], { retryCount: 1 }), { calls: 2, waits: [250] })
assert.deepEqual(await attemptsFor([kinded('definitive')], { retryCount: 1 }), { calls: 1, waits: [] })
assert.deepEqual(await attemptsFor([failure()], { retryCount: 0 }), { calls: 1, waits: [] })

// 同一曲目 10 秒内再次刷新会被节流
assert.equal(PLAYBACK_REFRESH_COOLDOWN_MS, 10_000)
const last = { key: 'netease:1', at: 1_000 }
assert.equal(shouldThrottlePlaybackRefresh(last, 'netease:1', 1_000 + 9_000), true)
assert.equal(shouldThrottlePlaybackRefresh(last, 'netease:1', 1_000 + 10_000), false)
assert.equal(shouldThrottlePlaybackRefresh(last, 'netease:2', 1_000 + 1_000), false)
assert.equal(shouldThrottlePlaybackRefresh(null, 'netease:1', 0), false)

// 缺 GVS PO token 按后端的固定短码挑文案，其它信息里出现的同名词不算
const poTokenError = code => `API error: YouTube GVS PO token unavailable: ${code}`
assert.equal(poTokenUnavailableCode(poTokenError('empty')), 'empty')
assert.equal(poTokenUnavailableCode(poTokenError('timeout')), 'timeout')
assert.equal(poTokenUnavailableCode('API error: YouTube playback failed: WEB_REMIX:no_playable_audio'), null)
assert.equal(poTokenUnavailableCode(poTokenError('other')), null)
assert.equal(
  playbackFailureMessageKey('po_token_unavailable', poTokenError('empty')),
  'player.playback_youtube_po_token_unavailable_empty',
)
assert.equal(
  playbackFailureMessageKey('po_token_unavailable', poTokenError('timeout')),
  'player.playback_youtube_po_token_unavailable_timeout',
)

// 每种失败原因在四种语言里都有提示文案
for (const locale of ['zh-CN', 'en', 'zh-TW', 'ja']) {
  const messages = JSON.parse(await readFile(new URL(`../src/i18n/${locale}.json`, import.meta.url), 'utf8'))
  const keys = [
    ...PLAYBACK_FAILURE_REASONS.map(reason => playbackFailureMessageKey(reason)),
    ...['empty', 'timeout'].map(code => playbackFailureMessageKey('po_token_unavailable', poTokenError(code))),
    'player.playback_preview_only',
    'player.playback_network_error',
  ]
  for (const key of keys) {
    const value = key.split('.').reduce((node, part) => node?.[part], messages)
    assert.equal(typeof value, 'string', `${locale} is missing ${key}`)
  }
  for (const code of ['empty', 'timeout']) {
    assert.match(messages.player[`playback_youtube_po_token_unavailable_${code}`], /\{code\}/, `${locale} ${code} shows the short code`)
  }
}

console.log('playback failure retry and message tests passed')
