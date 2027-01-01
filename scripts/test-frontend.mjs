import { spawn } from 'node:child_process'
import { readFile } from 'node:fs/promises'
import { availableParallelism } from 'node:os'

const manifest = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8'))
const tests = Object.entries(manifest.scripts).filter(([name]) => name.startsWith('test:')).map(([name, command]) => {
  const match = /^node (scripts\/[a-z0-9.-]+\.mjs)$/.exec(command)
  if (!match) throw new Error(`Unsupported regression command: ${name}`)
  return { name, script: match[1] }
})
if (!tests.length) throw new Error('No regression scripts found')

// 每个脚本都是独立进程，互不影响；输出等它结束再一起打印，不会混在一起
function run({ name, script }) {
  return new Promise((resolve) => {
    const child = spawn(process.execPath, [script], { cwd: new URL('../', import.meta.url), stdio: ['ignore', 'pipe', 'pipe'] })
    const output = { stdout: '', stderr: '' }
    for (const stream of ['stdout', 'stderr']) {
      child[stream].setEncoding('utf8')
      child[stream].on('data', (text) => { output[stream] += text })
    }
    child.on('error', error => resolve({ name, ...output, error, passed: false }))
    child.on('close', status => resolve({ name, ...output, passed: status === 0 }))
  })
}

let failed = 0
const waiting = [...tests]
await Promise.all(Array.from({ length: Math.min(availableParallelism(), tests.length) }, async () => {
  while (waiting.length) {
    const result = await run(waiting.shift())
    if (result.stderr) process.stderr.write(result.stderr)
    if (result.passed) {
      console.log(`PASS ${result.name}`)
      continue
    }
    failed++
    console.error(`FAIL ${result.name}`)
    if (result.error) console.error(result.error)
    process.stdout.write(result.stdout)
  }
}))
console.log(`Frontend regression scripts: ${tests.length - failed} passed, ${failed} failed`)
if (failed) process.exitCode = 1
