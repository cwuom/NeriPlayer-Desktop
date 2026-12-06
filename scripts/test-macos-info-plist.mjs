import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'

const read = path => readFile(new URL(`../${path}`, import.meta.url), 'utf8')
const plist = await read('src-tauri/Info.plist')
const discovery = await read('src-tauri/crates/neri-lanltw/src/net/discovery.rs')

function valueAfterKey(key) {
  const match = new RegExp(`<key>${key}</key>\\s*(<string>[^<]*</string>|<array>[\\s\\S]*?</array>)`).exec(plist)
  assert.ok(match, `Info.plist is missing ${key}`)
  return match[1]
}

const description = valueAfterKey('NSLocalNetworkUsageDescription').replace(/<\/?string>/g, '').trim()
assert.ok(description.length > 0, 'NSLocalNetworkUsageDescription must explain why the local network is used')

// 广播的服务类型改了而 plist 没跟上，系统会静默拦掉房间发现
const serviceType = /const SERVICE_TYPE: &str = "([^"]+)\.local\.";/.exec(discovery)?.[1]
assert.ok(serviceType, 'discovery.rs SERVICE_TYPE not found')
const services = [...valueAfterKey('NSBonjourServices').matchAll(/<string>([^<]+)<\/string>/g)].map(match => match[1])
assert.ok(services.includes(serviceType), `NSBonjourServices must declare ${serviceType}, got ${services.join(', ')}`)

console.log('macOS Info.plist declares local network access for', serviceType)
