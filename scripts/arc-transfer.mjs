// Summarize complete logs from arc_b580_transfer_ab. Debug Layer runs excluded.
import { readFileSync } from 'node:fs'
import { strict as assert } from 'node:assert'
import { createHash } from 'node:crypto'

const files = process.argv.slice(2)
assert(files.length)
const seen = new Set()
const series = new Map()
for (const path of files) {
  const bytes = readFileSync(path)
  const hash = createHash('sha256').update(bytes).digest('hex')
  assert(!seen.has(hash), 'duplicate run')
  seen.add(hash)
  const log = bytes.toString(bytes.readUInt16LE() === 0xfeff ? 'utf16le' : 'utf8')
  assert(log.includes('completed debug=false rounds=156') && log.includes('test result: ok. 1 passed'))
  const pairs = new Map()
  for (const [, n, i, direct, write, total] of log.matchAll(/^arc_transfer,(\d+),(\d+),(true|false),(\d+),(\d+)\r?$/gm)) {
    const key = [n,i,direct].join()
    assert(!pairs.has(key) && +total >= +write && +write > 0)
    pairs.set(key, [+write / 1000, +total / 1000])
  }
  assert.equal(pairs.size, 156)
  for (const size of [65536, 1048576, 4194304]) {
    if (!series.has(size)) series.set(size, [])
    for (let i = 0; i < 26; i++) {
      const pair = [false,true].map(mode => pairs.get([size,i,mode].join()))
      assert(pair.every(Boolean))
      if (i >= 2) series.get(size).push(pair)
    }
  }
}
function summary(values) {
  const sorted = values.toSorted((a,b) => a-b)
  return [0.5,0.95].map(q => +sorted[Math.ceil(q * sorted.length) - 1].toFixed(2))
}
const data = Array.from(series, ([bytes, pairs]) => ({
  bytes, pairs: pairs.length,
  stagedWrite: summary(pairs.map(([s]) => s[0])),
  mappedWrite: summary(pairs.map(([,m]) => m[0])),
  stagedTotal: summary(pairs.map(([s]) => s[1])),
  mappedTotal: summary(pairs.map(([,m]) => m[1])),
  mappedMinusStaged: summary(pairs.map(([s,m]) => m[1]-s[1])),
  mappedFaster: pairs.filter(([s,m]) => m[1] < s[1]).length,
}))
console.log(JSON.stringify({unit:'us', quantiles:['p50','p95'], hashes:[...seen], data}, null, 2))
