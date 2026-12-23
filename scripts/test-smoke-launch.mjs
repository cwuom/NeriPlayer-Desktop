// 用假的应用检验 scripts/smoke/launch-app.mjs：该通过的通过，各种打不开的情形都要报出来
import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import {
  FAILED_MESSAGE, interfaceState, isolatedEnvironment, READY_MESSAGE, REOPENED_MESSAGE, smokeTest,
} from './smoke/launch-app.mjs'

const rust = await readFile(new URL('../src-tauri/src/commands/settings_cmd.rs', import.meta.url), 'utf8')
assert.ok(rust.includes(`"${READY_MESSAGE}"`) && rust.includes(`"${FAILED_MESSAGE}"`), 'the app logs what the smoke test waits for')
const main = await readFile(new URL('../src-tauri/src/main.rs', import.meta.url), 'utf8')
assert.ok(main.includes(`"${REOPENED_MESSAGE}"`), 'the running app logs that it was opened again')

assert.equal(interfaceState('starting'), null)
assert.equal(interfaceState(`x ${READY_MESSAGE}`), 'ready')
assert.equal(interfaceState(`x ${FAILED_MESSAGE}`), 'failed')
assert.equal(interfaceState(`x ${READY_MESSAGE}\r\ny`), 'ready')
assert.equal(interfaceState(`x WebView2 process failed (${READY_MESSAGE}: false, graphics: Auto) -> Restart`), null)
assert.equal(interfaceState(`x ${READY_MESSAGE}\nx ${FAILED_MESSAGE}`), 'failed', 'the last verdict counts')

const linux = isolatedEnvironment('linux', '/tmp/home', { PATH: '/bin', XDG_DATA_HOME: '/home/me/.local/share' })
assert.equal(linux.dataDir, join('/tmp/home', '.local/share'))
assert.equal(linux.env.XDG_DATA_HOME, linux.dataDir)
assert.equal(isolatedEnvironment('darwin', '/tmp/home', {}).env.HOME, '/tmp/home')

const root = mkdtempSync(join(tmpdir(), 'neri-smoke-test-'))
const app = join(root, 'app.mjs')
// 第一个实例写日志后一直运行，第二个发现锁文件就告诉它一声再退出；行为由参数决定
writeFileSync(app, `
import { appendFileSync, existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
const [behaviour, data] = process.argv.slice(2)
const logs = join(data, 'NeriPlayer', 'logs')
const lock = join(data, 'lock')
const log = join(logs, 'neri-player.log')
const say = message => appendFileSync(log, 'x ' + message + '\\n')
if (existsSync(lock) && behaviour !== 'twice') {
  if (behaviour !== 'deaf') say('${REOPENED_MESSAGE}')
  process.exit(0)
}
mkdirSync(join(logs, 'crashes'), { recursive: true })
writeFileSync(lock, '')
if (behaviour === 'exits') process.exit(3)
if (behaviour !== 'silent') say(behaviour === 'broken' ? '${FAILED_MESSAGE}' : '${READY_MESSAGE}')
if (behaviour === 'fails') setTimeout(() => say('${FAILED_MESSAGE}'), 1500)
if (behaviour === 'crashes') writeFileSync(join(logs, 'crashes', 'crash-1.txt'), 'panic')
if (behaviour === 'dies') setTimeout(() => process.exit(1), 100)
setInterval(() => {}, 1000)
`)

const expectations = {
  works: null,
  exits: /exited with 3 before its interface loaded/,
  silent: /was not ready/,
  broken: /failed to load/,
  dies: /right after its interface loaded/,
  fails: /failed after it had loaded/,
  deaf: /never heard about the second launch/,
  twice: /second launch kept running/,
  crashes: /crash report/,
}
const quiet = console.error
console.error = () => {}
try {
  await Promise.all(Object.entries(expectations).map(async ([behaviour, expected]) => {
    const dataDir = join(root, behaviour)
    // 上次运行留下的日志和崩溃报告不能影响这次的结论
    const logs = join(dataDir, 'NeriPlayer', 'logs')
    mkdirSync(join(logs, 'crashes'), { recursive: true })
    writeFileSync(join(logs, 'earlier.log'), `x ${behaviour === 'works' ? FAILED_MESSAGE : `${READY_MESSAGE}\nx ${REOPENED_MESSAGE}`}\n`)
    writeFileSync(join(logs, 'crashes', 'earlier.txt'), 'panic')
    const problems = await smokeTest(process.execPath, [app, behaviour, dataDir], {
      env: process.env,
      dataDir,
      timings: { ready: behaviour === 'silent' ? 2_000 : 15_000, settle: behaviour === 'fails' ? 4_000 : 1_500, second: ['twice', 'deaf'].includes(behaviour) ? 1_500 : 15_000 },
    })
    if (expected) assert.match(problems.join('\n'), expected, behaviour)
    else assert.deepEqual(problems, [], behaviour)
  }))
} finally {
  console.error = quiet
  rmSync(root, { recursive: true, force: true })
}
console.log('smoke launch tests passed')
