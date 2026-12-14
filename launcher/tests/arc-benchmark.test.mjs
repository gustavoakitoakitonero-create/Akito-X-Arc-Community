import { test } from 'node:test'
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { analyse } from '../../scripts/arc-benchmark.mjs'

const source = readFileSync(new URL('../../crates/larp-gpu/src/arc_bench.rs',import.meta.url),'utf8')
const header = source.match(/"(frame,interval_us,draws,[^"]+)"/)[1]

function recording(fps) {
  const time = n => Math.round(n * 1e6 / fps)
  const rows = Array.from({length:120*fps}, (_,i) =>
    [i+1,time(i+1)-time(i),2500,10,0,100,2,500,0,0,20,0,0].join(','))
  return [header,...rows]
}

test('30 and 60 Hz include all producer intervals; no automatic proof of gameplay', () => {
  for (const hz of [30,60]) {
    const report = analyse(recording(hz).join('\r\n'))
    assert.equal(report.base_fps,hz)
    assert.equal(report.budgets[0].frames_above_budget,0)
    assert.equal(report.budgets[1].frames_above_budget,hz === 60 ? 0 : 3600)
    assert.equal(report.duration_s,120)
    assert.equal(report.successful_present_intervals,120*hz)
    assert.equal(report.rendered_frames_verified,null)
    assert.equal(report.displayed_frames_verified,null)
    assert.ok(Math.abs(report.low_0_1pct_fps - hz) < 0.01)
    assert.equal(report.gameplay,undefined)
  }
})

test('a long stall remains visible in the tail, PSO counter and worst interval', () => {
  const lines = recording(30)
  lines[3600]='3600,350000,1,0,0,0,0,0,0,0,0,0,300000'
  const r = analyse(lines.join('\n'))
  assert.equal(r.worst_ms,350)
  assert.equal(r.longest[0].frame,3600)
  assert.equal(r.frames_at_most_one_draw,1)
  assert.equal(r.counters[0].counter,'pso_wait_us')
  assert.ok(r.low_1pct_fps < 24)
  assert.ok(r.low_0_1pct_fps < r.low_1pct_fps)
  assert.equal(r.min_instant_fps,2.857)
  assert.ok(Math.abs(r.max_instant_fps - 30) < 0.01)
})

test('reject truncated, noncontiguous or combined captures', () => {
  const lines = recording(30)
  assert.throws(()=>analyse(lines.slice(0,-1).join('\n')), /120 segundos/)
  assert.throws(()=>analyse([...lines,lines[1].replace(/^1,/, '3601,')].join('\n')), /misturadas/)
  lines[10]=lines[11]
  assert.throws(()=>analyse(lines.join('\n')), /sequência/)
})
