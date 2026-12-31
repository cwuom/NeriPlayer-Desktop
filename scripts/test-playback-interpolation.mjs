import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import ts from 'typescript'
import { ref } from 'vue'

// player store 拆成 player.ts 与 player/ 下的切片，拼接全部源码后按名称查找实现
const playerDir = new URL('../src/stores/player/', import.meta.url)
const playerFiles = [new URL('../src/stores/player.ts', import.meta.url),
  ...readdirSync(playerDir).filter(name => name.endsWith('.ts')).sort().map(name => new URL(name, playerDir))]
const source = playerFiles.map(file => readFileSync(file, 'utf8')).join('\n')
const parsed = ts.createSourceFile('player.ts', source, ts.ScriptTarget.ES2022, true)
const names = new Set(['commitBackendPosition', 'clampPlaybackPosition', '_startInterpolationLoop',
  '_catchUpRenderedPosition', '_wakeInterpolation', 'createPositionFrames', 'easePosition'])
const functions = []
function visit(node) {
  if (ts.isFunctionDeclaration(node) && names.has(node.name?.text)) functions.push(node.getText(parsed))
  ts.forEachChild(node, visit)
}
visit(parsed)
assert.equal(functions.length, names.size)
const declarations = parsed.statements.filter(node =>
  ts.isVariableStatement(node) && node.declarationList.declarations.some(declaration =>
    /^_interp|^POSITION_|^CLOCK_JUMP_/.test(declaration.name.getText(parsed)),
  ),
).map(node => node.getText(parsed))
const compiled = ts.transpileModule([...declarations, ...functions].join('\n'), {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText

function runtime({ speed = 1, duration = 180_000 } = {}) {
  let now = 100
  const frames = []
  const timers = new Map()
  let lastTimer = 0
  const context = {
    exports: {},
    performance: { now: () => now },
    requestAnimationFrame: callback => { frames.push(callback); return frames.length },
    setTimeout: (callback, delay) => { timers.set(++lastTimer, { callback, at: now + delay }); return lastTimer },
    clearTimeout: id => { timers.delete(id) },
    durationMs: ref(duration), currentTrack: ref({ durationMs: duration }),
    positionMs: ref(10_000), interpolatedPositionMs: ref(10_000),
  }
  const methods = new Function(...Object.keys(context), `
    let pendingSeek = null;
    ${compiled}
    _interpAnchorMs = 10000;
    _interpAnchorTime = performance.now();
    _interpRenderedMs = 10000;
    _interpIsPlaying = true;
    _interpDurationMs = durationMs.value;
    _interpSpeed = ${speed};
    _startInterpolationLoop();
    return {
      commitBackendPosition,
      pause: () => { _interpIsPlaying = false; },
      seek: targetMs => { pendingSeek = { targetMs }; },
      addPositionView: _interpFrames.addView,
    };
  `)(...Object.values(context))
  return {
    ...methods,
    get position() { return context.interpolatedPositionMs.value },
    get queuedFrames() { return frames.length },
    get sleeping() { return timers.size > 0 },
    backend(time, position) { now = time; methods.commitBackendPosition(position, duration) },
    frame(time) {
      now = time
      const callback = frames.shift()
      assert.ok(callback, 'interpolation has a scheduled frame')
      callback(time)
    },
    /** 按 60 fps 走到 until，像浏览器一样先到期定时器、再跑这一帧的回调；返回实际跑过的回调数 */
    play(until, onFrame) {
      let ran = 0
      while (now + 1000 / 60 <= until) {
        now += 1000 / 60
        for (const [id, timer] of [...timers]) if (timer.at <= now) { timers.delete(id); timer.callback() }
        for (const callback of frames.splice(0)) { callback(now); ran++ }
        onFrame?.(now)
      }
      return ran
    },
  }
}

let passed = 0, failed = 0
function regression(name, run) {
  try { run(); passed++; console.log(`PASS ${name}`) }
  catch (error) { failed++; console.error(`FAIL ${name}: ${error.stack}`) }
}

regression('returning after backend progress continued does not count background time twice', () => {
  const r = runtime()
  r.frame(100)
  for (let elapsed = 200; elapsed <= 10_000; elapsed += 200) r.backend(100 + elapsed, 10_000 + elapsed)
  r.frame(10_100)
  assert.equal(r.position, 20_000)
  r.backend(10_300, 20_200)
  r.frame(10_300)
  assert.ok(r.position >= 20_200 && r.position < 20_500, 'progress remains aligned after recovery')
})

regression('returning without any background events uses the anchor once', () => {
  const r = runtime()
  r.frame(100)
  r.frame(10_100)
  assert.equal(r.position, 20_000)
})

regression('short background gaps recover without a permanent lead below the clock jump guard', () => {
  const r = runtime()
  r.frame(100)
  r.backend(2100, 12_000)
  r.frame(2100)
  assert.equal(r.position, 12_000)
})

regression('foreground recovery applies playback speed once', () => {
  const r = runtime({ speed: 2 })
  r.frame(100)
  r.backend(10_100, 30_000)
  r.frame(10_100)
  assert.equal(r.position, 30_000)
})

regression('background buffering recovers to the latest backend position', () => {
  const r = runtime()
  r.frame(100)
  r.backend(10_100, 10_400)
  r.frame(10_100)
  assert.equal(r.position, 10_400)
})

regression('normal frames keep advancing smoothly after recovery', () => {
  const r = runtime()
  r.frame(100)
  r.frame(10_100)
  const restored = r.position
  r.frame(10_116)
  assert.ok(r.position > restored && r.position <= restored + 32)
  const previous = r.position
  r.frame(10_132)
  assert.ok(r.position > previous && r.position <= previous + 32)
})

regression('a pending seek stays frozen through a background frame gap', () => {
  const r = runtime()
  r.frame(100)
  r.seek(45_000)
  r.frame(10_100)
  assert.equal(r.position, 45_000)
})

regression('a pause during background playback restores the paused position and stops the loop', () => {
  const r = runtime()
  r.frame(100)
  r.pause()
  r.backend(10_100, 15_000)
  r.frame(10_100)
  assert.equal(r.position, 15_000)
  assert.equal(r.queuedFrames, 0)
})

// 1000 px 的进度条、三分钟的歌：约 180 ms 走一个像素
const pixelMs = 180
const pixelOf = position => Math.round(position / pixelMs)
const nextPixel = position => (pixelOf(position) + 0.5) * pixelMs

/** 播放 seconds 秒，后端每 200 ms 报一次位置；记录进度条每次换像素发生在第几帧 */
function pixelChanges({ relaxed, backendAt = elapsed => elapsed, seconds = 6 }) {
  const r = runtime()
  if (relaxed) r.addPositionView(nextPixel)
  const changes = []
  let shown = null, frame = 0, ran = 0
  for (let elapsed = 200; elapsed <= seconds * 1000; elapsed += 200) {
    ran += r.play(100 + elapsed, () => {
      frame++
      if (pixelOf(r.position) !== shown) { shown = pixelOf(r.position); changes.push([frame, shown]) }
    })
    r.backend(100 + elapsed, 10_000 + backendAt(elapsed))
  }
  return { changes, ran }
}

regression('a progress bar that says when it moves next shows every pixel in the same frame with far fewer wakeups', () => {
  const everyFrame = pixelChanges({ relaxed: false })
  const relaxed = pixelChanges({ relaxed: true })
  assert.deepEqual(relaxed.changes.map(([, pixel]) => pixel), everyFrame.changes.map(([, pixel]) => pixel))
  for (const [index, [frame]] of relaxed.changes.entries()) {
    assert.ok(Math.abs(frame - everyFrame.changes[index][0]) <= 1, `pixel ${index} moved in frame ${frame}, expected ${everyFrame.changes[index][0]}`)
  }
  assert.ok(relaxed.ran * 4 < everyFrame.ran, `${relaxed.ran} of ${everyFrame.ran} frames`)
})

regression('buffering and a late clock are eased the same way whether or not the clock sleeps', () => {
  // 第 2 秒起后端停 1 秒，之后落后 1 秒继续
  const backendAt = elapsed => (elapsed <= 2000 ? elapsed : Math.max(2000, elapsed - 1000))
  const everyFrame = pixelChanges({ relaxed: false, backendAt })
  const relaxed = pixelChanges({ relaxed: true, backendAt })
  assert.deepEqual(relaxed.changes.map(([, pixel]) => pixel), everyFrame.changes.map(([, pixel]) => pixel))
  for (const [index, [frame]] of relaxed.changes.entries()) {
    assert.ok(Math.abs(frame - everyFrame.changes[index][0]) <= 3, `pixel ${index} moved in frame ${frame}, expected ${everyFrame.changes[index][0]}`)
  }
})

regression('a sleeping clock wakes for a view that needs every frame and sleeps again afterwards', () => {
  const r = runtime()
  r.addPositionView(nextPixel)
  r.play(400)
  assert.equal(r.sleeping, true)
  const release = r.addPositionView(position => position)
  assert.equal(r.sleeping, false)
  assert.ok(r.play(900) >= 28, 'every frame is rendered while the second view is open')
  release()
  r.play(1100)
  assert.equal(r.sleeping, true)
})

regression('the last view leaving returns the clock to every frame', () => {
  const r = runtime()
  const release = r.addPositionView(nextPixel)
  r.play(400)
  release()
  assert.ok(r.play(900) >= 28)
})

regression('pausing while the clock sleeps stops the loop without moving the position on', () => {
  const r = runtime()
  r.addPositionView(nextPixel)
  r.play(400)
  assert.equal(r.sleeping, true)
  r.pause()
  r.backend(450, 10_350)
  r.play(1500)
  assert.equal(r.position, 10_350)
  assert.equal(r.queuedFrames, 0)
  assert.equal(r.sleeping, false)
})

// 逐帧变化的位置只有这些地方在读；新增读者要先决定是否登记（见 positionFrames.ts 的 addView）
regression('every reader of the per-frame position has decided how often it needs one', () => {
  const root = new URL('../src/', import.meta.url)
  const readers = readdirSync(root, { recursive: true })
    .filter(name => /\.(vue|ts)$/.test(name) && !name.includes('__tests__'))
    .map(name => name.replaceAll('\\', '/'))
    .filter(name => /player\.(interpolatedPositionMs|interpolatedProgress|currentTimeFormatted)\b/.test(readFileSync(new URL(name, root), 'utf8')))
  // 桌面歌词和菜单栏只在暂停时读，播放中读了就会每帧重跑
  const whilePaused = ['integrations/desktopLyrics.ts', 'integrations/tray.ts']
  assert.deepEqual(readers.sort(), ['components/MiniPlayer.vue', 'components/NowPlaying.vue', 'components/bilibili/BiliVideoSkipDialog.vue', ...whilePaused])
  for (const name of whilePaused) {
    const guarded = readFileSync(new URL(name, root), 'utf8').replaceAll('player.isPlaying ? null : player.interpolatedPositionMs', '')
    assert.doesNotMatch(guarded, /player\.interpolated/, `${name} must not follow every frame while playing`)
  }
})

console.log(`Playback interpolation regressions: ${passed} passed, ${failed} failed`)
if (failed) process.exitCode = 1
