// 下载已发布的模型，供真模型测试使用：node scripts/neural/fetch-models.mjs <目录>
// 文件名、发布标签和 SHA-256 直接从 neri-neural 的 assets.rs 读，只在那里维护一份
import { createHash } from 'node:crypto'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const directory = process.argv[2]
if (!directory) {
  console.error('usage: node scripts/neural/fetch-models.mjs <directory>')
  process.exit(2)
}

const source = readFileSync(new URL('../../src-tauri/crates/neri-neural/src/assets.rs', import.meta.url), 'utf8')
  .split('#[cfg(test)]')[0]
const releases = source.match(/const RELEASES: &str = "([^"]+)"/)[1]
const alignRelease = source.match(/const ALIGN_RELEASE: &str = "([^"]+)"/)[1]
const files = [...source.matchAll(/name: "([^"]+)",\s+release: (?:"([^"]+)"|ALIGN_RELEASE),\s+size: [\d_]+,\s+sha256: "([0-9a-f]{64})"/g)]
  .map(([, name, release, sha256]) => ({ name, release: release ?? alignRelease, sha256 }))
if (files.length !== 5) throw new Error(`expected 5 model files in assets.rs, found ${files.length}`)

const matches = (bytes, { sha256 }) => createHash('sha256').update(bytes).digest('hex') === sha256
mkdirSync(directory, { recursive: true })
for (const file of files) {
  const destination = join(directory, file.name)
  try {
    if (matches(readFileSync(destination), file)) {
      console.log(`${file.name} is up to date`)
      continue
    }
  } catch { /* 还没下载 */ }
  const response = await fetch(`${releases}/${file.release}/${file.name}`, { signal: AbortSignal.timeout(300_000) })
  if (!response.ok) throw new Error(`${file.name}: HTTP ${response.status}`)
  const bytes = Buffer.from(await response.arrayBuffer())
  if (!matches(bytes, file)) throw new Error(`${file.name} does not match its SHA-256`)
  writeFileSync(destination, bytes)
  console.log(`${file.name} downloaded`)
}
