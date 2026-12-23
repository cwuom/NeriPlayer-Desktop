// 真正启动一次装好的应用：界面要能加载完、之后稳定运行、再次打开时让位给已有的实例。
// 编译和单测都通过，也可能因为缺动态库、WebView 起不来、签名或打包漏文件而打不开。
// 用法：CI=true node scripts/smoke/launch-app.mjs <可执行文件> [参数...]
// 只在 CI 上运行：它会写应用数据目录，本机开着 NeriPlayer 时第二个实例还会把它唤到前台。
// Linux 需要显示服务器和会话总线：xvfb-run -a dbus-run-session -- node scripts/smoke/launch-app.mjs ...

import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const APP_IDENTIFIER = 'moe.ouom.neriplayer.desktop'
/** 与 startup_ready 命令、单实例回调写的日志一致 */
export const READY_MESSAGE = 'interface ready'
export const FAILED_MESSAGE = 'interface failed to load'
export const REOPENED_MESSAGE = 'opened again, showing the window'

const sleep = ms => new Promise(done => setTimeout(done, ms))

/** macOS 与 Linux 把主目录指到临时目录；Windows 的已知文件夹不看环境变量，只能用真实的 */
export function isolatedEnvironment(platform, home, env = process.env) {
  if (platform === 'win32') return { env: { ...env }, dataDir: env.APPDATA }
  const isolated = { ...env, HOME: home }
  if (platform === 'darwin') return { env: isolated, dataDir: join(home, 'Library', 'Application Support') }
  for (const [name, directory] of [['XDG_DATA_HOME', '.local/share'], ['XDG_CONFIG_HOME', '.config'], ['XDG_CACHE_HOME', '.cache']]) {
    isolated[name] = join(home, directory)
  }
  return { env: isolated, dataDir: isolated.XDG_DATA_HOME }
}

function readLogs(logDir) {
  if (!existsSync(logDir)) return new Map()
  return new Map(readdirSync(logDir)
    .filter(name => name.endsWith('.log'))
    .map(name => [name, readFileSync(join(logDir, name), 'utf8')]))
}

function crashReports(logDir) {
  const directory = join(logDir, 'crashes')
  return existsSync(directory) ? readdirSync(directory).map(name => join(directory, name)) : []
}

/**
 * 日志里最后一次的结论；还没有结论时返回 null。
 * 要整条消息对得上：WebView 出故障的日志里也有 `(interface ready: false, …)`
 */
export function interfaceState(log) {
  let state = null
  for (const line of log.split(/\r?\n/)) {
    if (line.endsWith(` ${READY_MESSAGE}`)) state = 'ready'
    else if (line.endsWith(` ${FAILED_MESSAGE}`)) state = 'failed'
  }
  return state
}

const HAS_PROCESS_GROUPS = process.platform !== 'win32'
/** 启动过、还没清理的应用 */
const running = new Set()

function launch(command, args, env) {
  const child = spawn(command, args, { env, stdio: ['ignore', 'pipe', 'pipe'], detached: HAS_PROCESS_GROUPS })
  const state = { child, output: '', exit: null }
  running.add(state)
  for (const stream of [child.stdout, child.stderr]) stream.on('data', data => { state.output += data })
  child.on('error', (error) => { state.exit = `could not start: ${error.message}` })
  child.on('exit', (code, signal) => { state.exit ??= `exited with ${signal ?? code}`; state.code = code })
  return state
}

/** AppImage 的启动器会再开一个进程运行应用，只结束启动器的话应用还在，所以整组一起结束 */
function signal({ child }, name) {
  if (!HAS_PROCESS_GROUPS || !child.pid) return child.kill(name)
  try {
    return process.kill(-child.pid, name)
  } catch {
    // 整组都已经退出
    return false
  }
}

async function stop(app) {
  signal(app, 'SIGTERM')
  await waitFor(() => app.exit, 5_000)
  signal(app, 'SIGKILL')
  // 还有进程占着管道时，node 会一直等下去
  app.child.stdout.destroy()
  app.child.stderr.destroy()
  running.delete(app)
}

/** 应用在自己的进程组里，收不到终端的 Ctrl-C，检查被中断时要替它转达 */
function stopAppsWhenInterrupted() {
  for (const [name, exitCode] of [['SIGHUP', 129], ['SIGINT', 130], ['SIGTERM', 143]]) {
    process.once(name, () => {
      for (const app of running) signal(app, 'SIGKILL')
      process.exit(exitCode)
    })
  }
}

async function waitFor(condition, timeoutMs) {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    if (condition()) return true
    await sleep(200)
  }
  return condition()
}

/** 返回发现的问题，空数组表示通过 */
export async function smokeTest(command, args, { env, dataDir, timings }) {
  const logDir = join(dataDir, 'NeriPlayer', 'logs')
  const settingsDir = join(dataDir, APP_IDENTIFIER)
  mkdirSync(settingsDir, { recursive: true })
  const settings = join(settingsDir, 'settings.json')
  if (!existsSync(settings)) writeFileSync(settings, JSON.stringify({ appSettings: { logToFile: true, logLevel: 'info' } }))

  const problems = []
  // Windows 用的是真实目录，可能留着上次运行的日志和崩溃报告
  const earlierLogs = readLogs(logDir)
  const earlierCrashes = crashReports(logDir)
  const newLog = () => [...readLogs(logDir)]
    .map(([name, text]) => text.slice(earlierLogs.get(name)?.length ?? 0))
    .join('\n')
  const started = Date.now()
  const first = launch(command, args, env)
  try {
    await waitFor(() => first.exit || interfaceState(newLog()), timings.ready)
    const state = interfaceState(newLog())
    if (state !== 'ready') {
      problems.push(first.exit ? `the app ${first.exit} before its interface loaded`
        : state === 'failed' ? 'the interface reported that it failed to load'
          : `the interface was not ready after ${timings.ready / 1000} s`)
      return problems
    }
    console.log(`interface ready after ${((Date.now() - started) / 1000).toFixed(1)} s`)

    await waitFor(() => first.exit, timings.settle)
    if (first.exit) problems.push(`the app ${first.exit} right after its interface loaded`)
    else if (interfaceState(newLog()) !== 'ready') problems.push('the interface failed after it had loaded')

    const second = launch(command, args, env)
    const handedOver = await waitFor(() => second.exit, timings.second)
    // 退出后马上清理，拖久了它的进程组号可能已经归别的程序
    await stop(second)
    if (!handedOver) problems.push('a second launch kept running next to the first one')
    else if (second.code !== 0) problems.push(`a second launch ${second.exit} instead of handing over`)
    else if (!first.exit && !await waitFor(() => first.exit || newLog().includes(REOPENED_MESSAGE), timings.heard)) {
      problems.push('the running app never heard about the second launch')
    }
    if (first.exit && !problems.length) problems.push(`the app ${first.exit} when it was opened again`)
    problems.push(...crashReports(logDir)
      .filter(path => !earlierCrashes.includes(path))
      .map(path => `crash report: ${path}\n${readFileSync(path, 'utf8')}`))
    return problems
  } finally {
    await stop(first)
    if (problems.length) {
      console.error(`--- output\n${first.output.slice(-8_000)}\n--- log\n${newLog().slice(-8_000)}`)
    }
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [command, ...args] = process.argv.slice(2)
  if (!command || !process.env.CI) {
    console.error('usage: CI=true node scripts/smoke/launch-app.mjs <executable> [arguments...]')
    process.exit(2)
  }
  stopAppsWhenInterrupted()
  const home = mkdtempSync(join(tmpdir(), 'neri-smoke-'))
  const problems = await smokeTest(resolve(command), args, {
    ...isolatedEnvironment(process.platform, home),
    // 首次启动要建 WebView 的数据目录，CI 机器上又没有显卡，留足时间
    timings: { ready: 120_000, settle: 10_000, second: 30_000, heard: 30_000 },
  })
  rmSync(home, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 })
  for (const problem of problems) console.error(`::error title=App smoke test::${problem.split('\n')[0]}`)
  if (problems.length) process.exit(1)
  console.log('smoke test passed')
}
