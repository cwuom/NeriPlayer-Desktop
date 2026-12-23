// 用假的应用检验 scripts/smoke/launch-app.mjs：该通过的通过，各种打不开的情形都要报出来
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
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
import { spawn } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
const [behaviour, data] = process.argv.slice(2)
if (behaviour === 'wrapped') {
  // 和 AppImage 一样：自己只是启动器，真正的应用是子进程，接着用同一条输出管道
  const inner = spawn(process.execPath, [process.argv[1], 'works', data], { stdio: 'inherit' })
  appendFileSync(join(data, 'inner.pids'), inner.pid + '\\n')
  process.exit(await new Promise(done => inner.on('exit', done)) ?? 1)
}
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
// 测试自己被中断时没人来结束它，到时间就退出
setTimeout(() => process.exit(4), 60_000)
`)

const expectations = {
  works: null,
  wrapped: null,
  exits: /exited with 3 before its interface loaded/,
  silent: /was not ready/,
  broken: /failed to load/,
  dies: /right after its interface loaded/,
  fails: /failed after it had loaded/,
  deaf: /never heard about the second launch/,
  twice: /second launch kept running/,
  crashes: /crash report/,
}
/** 留下的进程占着输出管道，检查脚本就退不出来，CI 会一直等到超时 */
async function waitUntilGone(pids) {
  const isRunning = (pid) => {
    try { process.kill(pid, 0) } catch { return false }
    // 容器里的 1 号进程可能不回收孤儿：已经退出的进程仍查得到，状态是 Z
    try { return !/\) Z /.test(readFileSync(`/proc/${pid}/stat`, 'utf8')) } catch { return true }
  }
  for (let i = 0; i < 100 && pids.some(isRunning); i++) await new Promise(done => setTimeout(done, 100))
  const left = pids.filter(isRunning)
  for (const pid of left) process.kill(pid, 'SIGKILL')
  assert.deepEqual(left, [], 'the app is still running after the check')
}

/** 检查中途被中断时，应用也要一起结束 */
async function interrupt(name, exitCode) {
  const dataDir = join(root, name)
  mkdirSync(dataDir, { recursive: true })
  const script = fileURLToPath(new URL('./smoke/launch-app.mjs', import.meta.url))
  // 应用把日志写在别处，检查会一直等界面就绪
  const check = spawn(process.execPath, [script, process.execPath, app, 'wrapped', dataDir], {
    env: { ...process.env, CI: 'true', TMPDIR: root },
    stdio: 'ignore',
  })
  const exited = new Promise(done => check.on('exit', done))
  const innerPid = () => {
    const file = join(dataDir, 'inner.pids')
    // 换行是最后写的，没有它说明还没写完；写了一半的 pid 会指向别的进程
    const [, pid] = existsSync(file) ? readFileSync(file, 'utf8').match(/^(\d+)\n/) ?? [] : []
    return Number(pid) || null
  }
  for (let i = 0; i < 150 && !innerPid(); i++) await new Promise(done => setTimeout(done, 100))
  const pid = innerPid()
  check.kill(name)
  assert.equal(await exited, exitCode, name)
  assert.ok(pid, 'the app was started')
  await waitUntilGone([pid])
}

const quiet = console.error
console.error = () => {}
try {
  await Promise.all(Object.entries(expectations).map(async ([behaviour, expected]) => {
    const dataDir = join(root, behaviour)
    // 上次运行留下的日志和崩溃报告不能影响这次的结论
    const logs = join(dataDir, 'NeriPlayer', 'logs')
    mkdirSync(join(logs, 'crashes'), { recursive: true })
    writeFileSync(join(logs, 'earlier.log'), `x ${!expected ? FAILED_MESSAGE : `${READY_MESSAGE}\nx ${REOPENED_MESSAGE}`}\n`)
    writeFileSync(join(logs, 'crashes', 'earlier.txt'), 'panic')
    const problems = await smokeTest(process.execPath, [app, behaviour, dataDir], {
      env: process.env,
      dataDir,
      // 只有等着某件事不发生时才用短的限时，其余留足，机器忙时启动一个 node 也要几秒
      timings: {
        ready: behaviour === 'silent' ? 2_000 : 15_000,
        settle: behaviour === 'fails' ? 4_000 : 1_500,
        second: behaviour === 'twice' ? 1_500 : 15_000,
        heard: behaviour === 'deaf' ? 1_500 : 15_000,
      },
    })
    if (expected) assert.match(problems.join('\n'), expected, behaviour)
    else assert.deepEqual(problems, [], behaviour)
    if (behaviour === 'wrapped' && process.platform !== 'win32') {
      const inner = readFileSync(join(dataDir, 'inner.pids'), 'utf8').trim().split('\n').map(Number)
      assert.equal(inner.length, 2)
      await waitUntilGone(inner)
    }
  }))
  if (process.platform !== 'win32') await Promise.all([interrupt('SIGINT', 130), interrupt('SIGTERM', 143)])
} finally {
  console.error = quiet
  rmSync(root, { recursive: true, force: true })
}
// launch-linux.sh 的依赖检查：和脚本里一样开着 set -euo pipefail，用假的 dpkg 等命令跑真实的函数
function checkDependencies({ registered, declared = ['libc6', 'libgtk-3-0'], needed = ['libc.so.6'] }) {
  const script = readFileSync(process.env.NERI_LAUNCH_LINUX ?? new URL('./smoke/launch-linux.sh', import.meta.url), 'utf8')
  const functions = script.match(/^\w+\(\) \{\n[\s\S]*?^\}$/gm).filter(text => !text.startsWith('launch()'))
  const program = `
set -euo pipefail
package=neri
dpkg() {
  if [[ "$1" == -L ]]; then printf '%s\n' "$PROGRAM" /usr/lib/neri/libbundled.so.1; return; fi
  shift
  local path status=0
  for path in "$@"; do
    if [[ " $REGISTERED " == *" $path "* ]]; then echo "libc6:amd64: $path"; else status=1; fi
  done
  return "$status"
}
apt-cache() { printf '  Depends: %s\n' $DECLARED; }
objdump() { printf '  NEEDED               %s\n' $NEEDED; }
ldconfig() { printf '\tlibc.so.6 (libc6,x86-64) => /lib/x/libc.so.6\n'; seq 200000; }
realpath() { echo "/usr$1"; }
${functions.join('\n')}
check_declared_dependencies
echo checked`
  return spawnSync('bash', ['-c', program], {
    encoding: 'utf8',
    env: { PATH: process.env.PATH, PROGRAM: app, REGISTERED: registered.join(' '), DECLARED: declared.join(' '), NEEDED: needed.join(' ') },
  })
}
if (process.platform !== 'win32') {
  mkdirSync(root, { recursive: true })
  writeFileSync(app, '')
  try {
    for (const path of ['/lib/x/libc.so.6', '/usr/lib/x/libc.so.6']) {
      const result = checkDependencies({ registered: [path], needed: ['libc.so.6', 'libbundled.so.1'] })
      assert.equal(result.status, 0, `dpkg only knows ${path}: ${result.stderr}`)
      assert.equal(result.stdout, 'checked\n')
    }
    for (const [name, options] of Object.entries({
      'an undeclared package': { registered: ['/lib/x/libc.so.6'], declared: ['libgtk-3-0'] },
      'a library no package owns': { registered: [] },
      'a library that is not installed': { registered: [], needed: ['libmissing.so.1'] },
    })) {
      const result = checkDependencies(options)
      assert.equal(result.status, 1, name)
      assert.match(result.stderr, /Undeclared dependency/, name)
    }
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
}
console.log('smoke launch tests passed')
