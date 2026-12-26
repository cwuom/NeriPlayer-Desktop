// 前端构建先跑类型检查，子模块是空的时只会报一串找不到模块，这里提前说清楚怎么补
import { existsSync } from 'node:fs'

const required = ['vendor/applemusic-like-lyrics/packages/core/src', 'vendor/NeriPlayer-Core/mod/assets/mod']
const missing = required.filter(path => !existsSync(new URL(`../${path}`, import.meta.url)))
if (missing.length) {
  console.error(`Missing: ${missing.join(', ')}\nRun: git submodule update --init --recursive`)
  process.exit(1)
}
