import assert from 'node:assert/strict'
import { readdir, readFile } from 'node:fs/promises'
import { ref } from 'vue'
import ts from 'typescript'

// player store 拆成 player.ts、player/ 下的切片和「不喜欢」名单那一片，拼接全部源码后按名称查找实现
const playerDir = new URL('../src/stores/player/', import.meta.url)
const playerFiles = [new URL('../src/stores/player.ts', import.meta.url), new URL('../src/stores/heartbeat/playbackDislikes.ts', import.meta.url),
  ...(await readdir(playerDir)).filter(name => name.endsWith('.ts')).sort().map(name => new URL(name, playerDir))]
const source = (await Promise.all(playerFiles.map(file => readFile(file, 'utf8')))).join('\n')
const parsed = ts.createSourceFile('player.ts', source, ts.ScriptTarget.ES2022, true)
const names = ['pause', 'handleTrackEnded', 'stopLanAtTrackEnd', 'indexAhead', 'upcomingShuffled']
const functions = new Map()
function visit(node) {
  if (ts.isFunctionDeclaration(node) && names.includes(node.name?.text)) {
    functions.set(node.name.text, node.getText(parsed))
  }
  ts.forEachChild(node, visit)
}
visit(parsed)
for (const name of names) assert.ok(functions.has(name), `missing playback operation ${name}`)
const playbackQueue = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/playback/playbackQueue.ts', import.meta.url), 'utf8'), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText)(playbackQueue)
const compiled = ts.transpileModule(names.map(name => functions.get(name)).join('\n'), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText

function fixture({
  inRoom = true, controller = false, last = false, pendingReplay = -1,
  shuffle = false, shuffleBag = [], shuffleFuture = [], sleepTimerMode = null, lan = null,
} = {}) {
  let releasePause
  const pauseAck = new Promise(resolve => { releasePause = resolve })
  const calls = [], reports = []
  const currentTrack = ref({ id: 'netease:1', durationMs: 180000 })
  const lt = {
    roomId: inRoom ? 'room-1' : null, isController: controller,
    reportTrackFinished: id => reports.push(id),
  }
  const context = {
    lanTakeover: () => lan,
    currentTrack, durationMs: ref(180000), isPlaying: ref(true), isLoadingAudio: ref(false),
    hasPlaybackSession: ref(true), queue: ref(last ? [currentTrack.value] : [currentTrack.value, { id: 'netease:2' }]),
    queueIndex: ref(0), nextQueueOffset: ref(1), shuffleEnabled: ref(shuffle), repeatMode: ref('off'), sleepTimerMode: ref(sleepTimerMode),
    shuffleBag: ref(shuffleBag), shuffleFuture: ref(shuffleFuture),
    pendingReplayIndex: () => pendingReplay,
    firstPlayable: playbackQueue.firstPlayable, queueSkips: () => playbackQueue.NO_SKIPS, recordQueueEnd() {},
    useListenTogetherStore: () => lt,
    blockedByListenTogether: () => false, currentAudioFileMutation: () => null,
    markCommandSource() {}, freezeRenderedPosition() {}, persistCurrentLongFormProgress() {},
    persistLongFormProgress() {}, savePlayerState() {}, cancelSleepTimer() { calls.push('cancelSleepTimer') },
    playbackStartupWatchdog: { cancel() {} }, reportCompleted() {},
    sendPause: () => context.invoke('pause'),
    invoke: async command => { calls.push(command); await pauseAck },
    next: async () => { calls.push('next') }, play: async () => { calls.push('play') },
    seekTo: async (ms, source, options) => { calls.push(`seekTo:${ms}:${source}:refresh=${options?.refreshStream !== false}`) },
  }
  const methods = new Function(...Object.keys(context), `
    let playbackRequestToken = 1, loadedPlaybackRequestToken = 1
    let _interpIsPlaying = true, lastTrackEndedId = null, lastTrackEndedTime = 0, lastTrackEndedRequestToken = -1
    ${compiled}
    return {
      handleTrackEnded, stopLanAtTrackEnd,
      replaceTrack(id) { playbackRequestToken++; currentTrack.value = { id, durationMs: 180000 } },
    }
  `)(...Object.values(context))
  return { ...methods, currentTrack, lt, calls, reports, releasePause }
}

let passed = 0, failed = 0
async function test(name, run) {
  try { await run(); passed++; console.log(`PASS ${name}`) }
  catch (error) { failed++; console.error(`FAIL ${name}: ${error.message}`) }
}

await test('a listener reports the finished song after the native pause acknowledgment', async () => {
  const state = fixture()
  const ended = state.handleTrackEnded()
  assert.deepEqual(state.calls, ['pause'])
  assert.deepEqual(state.reports, [])
  state.releasePause()
  await ended
  assert.deepEqual(state.reports, ['netease:1'])
})

for (const id of ['netease:2', 'netease:1']) {
  await test(`a superseded playback session cannot report a finish after pause (${id})`, async () => {
    const state = fixture()
    const ended = state.handleTrackEnded()
    state.replaceTrack(id)
    state.releasePause()
    await ended
    assert.deepEqual(state.reports, [], 'an old finish must not advance the replacement playback session')
  })
}

await test('leaving and joining another room during pause cannot report an old finish to the new room', async () => {
  const state = fixture()
  const ended = state.handleTrackEnded()
  state.lt.roomId = 'room-2'
  state.releasePause()
  await ended
  assert.deepEqual(state.reports, [])
})

await test('duplicate native finish notifications do not report twice', async () => {
  const state = fixture()
  const first = state.handleTrackEnded()
  await state.handleTrackEnded()
  state.releasePause()
  await first
  assert.deepEqual(state.calls, ['pause'])
  assert.deepEqual(state.reports, ['netease:1'])
})

for (const config of [{ inRoom: false }, { controller: true }]) {
  await test(`local playback and the room controller keep normal queue advancement (${JSON.stringify(config)})`, async () => {
    const state = fixture(config)
    await state.handleTrackEnded()
    assert.deepEqual(state.calls, ['next'])
    assert.deepEqual(state.reports, [])
  })
}

for (const sleepTimerMode of [null, 'end_of_track']) {
  await test(`a LAN room advances itself; an end-of-track sleep timer only suspends this device (${sleepTimerMode})`, async () => {
    const lanCalls = []
    const lan = { suspend: () => lanCalls.push('suspend'), pause: () => lanCalls.push('pause') }
    const state = fixture({ sleepTimerMode, lan })
    await state.handleTrackEnded()
    assert.deepEqual(state.reports, [])
    assert.deepEqual(state.calls, sleepTimerMode ? ['cancelSleepTimer'] : [])
    assert.deepEqual(lanCalls, sleepTimerMode ? ['suspend'] : [])
  })
}

for (const [sleepTimerMode, lastInPlaylist, stops] of [
  [null, true, false], ['countdown', true, false],
  ['end_of_track', false, true], ['end_of_track', true, true],
  ['end_of_queue', false, false], ['end_of_queue', true, true],
]) {
  await test(`the end notice of a LAN host stops the timer that waits for it (${sleepTimerMode}, last=${lastInPlaylist})`, async () => {
    const lanCalls = []
    const state = fixture({ sleepTimerMode, lan: { suspend: () => lanCalls.push('suspend') } })
    await state.stopLanAtTrackEnd(lastInPlaylist)
    assert.deepEqual(lanCalls, stops ? ['suspend'] : [])
    assert.deepEqual(state.calls, stops ? ['cancelSleepTimer'] : [])
  })
}

await test('the own end of a song in a LAN room is not the end of the queue', async () => {
  const lanCalls = []
  const state = fixture({ last: true, sleepTimerMode: 'end_of_queue', lan: { suspend: () => lanCalls.push('suspend') } })
  await state.handleTrackEnded()
  assert.deepEqual(lanCalls, [])
  assert.deepEqual(state.calls, [])
})

await test('a pending replay advances a last track with repeat off', async () => {
  const state = fixture({ inRoom: false, last: true, pendingReplay: 0 })
  await state.handleTrackEnded()
  assert.deepEqual(state.calls, ['next'], 'the queued replay must be consumed instead of stopping at the queue end')
})

// Issue #99：队列末尾停下后，后端仍停在曲尾，界面却显示 ⏸ 或归零，前后端状态对不上
await test('the last track stops and rewinds the backend while staying paused', async () => {
  const state = fixture({ inRoom: false, last: true })
  const ended = state.handleTrackEnded()
  state.releasePause()
  await ended
  assert.deepEqual(state.calls, ['pause', 'seekTo:0:local_safety:refresh=false'],
    'a stopped queue must rewind the native session too, without re-resolving the stream and starting playback')
})

await test('an exhausted shuffle bag stops at the queue end instead of leaving the player marked as playing', async () => {
  const state = fixture({ inRoom: false, last: true, shuffle: true })
  const ended = state.handleTrackEnded()
  state.releasePause()
  await ended
  assert.deepEqual(state.calls, ['pause', 'seekTo:0:local_safety:refresh=false'],
    'next(false) returns without playing once the shuffle bag is empty, so the end must be handled here')
})

for (const config of [{ shuffleBag: [1] }, { shuffleFuture: [1] }]) {
  await test(`shuffle with unplayed tracks still advances (${JSON.stringify(config)})`, async () => {
    const state = fixture({ inRoom: false, shuffle: true, ...config })
    await state.handleTrackEnded()
    assert.deepEqual(state.calls, ['next'])
  })
}

await test('the end-of-queue sleep timer also fires when the shuffle bag is exhausted', async () => {
  const state = fixture({ inRoom: false, last: true, shuffle: true, sleepTimerMode: 'end_of_queue' })
  const ended = state.handleTrackEnded()
  state.releasePause()
  await ended
  assert.deepEqual(state.calls, ['pause', 'cancelSleepTimer'])
})

await test('a playback request started during the stop pause is not rewound', async () => {
  const state = fixture({ inRoom: false, last: true })
  const ended = state.handleTrackEnded()
  state.replaceTrack('netease:2')
  state.releasePause()
  await ended
  assert.deepEqual(state.calls, ['pause'], 'the rewind belongs to the finished request only')
})

console.log(`playback ended tests: ${passed} passed, ${failed} failed`)
if (failed) process.exitCode = 1
