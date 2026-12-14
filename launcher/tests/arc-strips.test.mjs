// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {stripsReport,relayReport} from '../../scripts/arc-strips.mjs'
const start=Date.parse('2026-12-12T11:00:00.000Z')
const at=ms=>new Date(start+ms).toISOString()
const input='Arc args landed window=33 list=10 slot=0 kind=0 rect=GeometryShader stage=f1 counted=false enabled=true words=120,1,0 pipeline=[vertex f1, pixel f2]'
const strip='Arc light strips window=33 list=10 slot=0 stage="f1" vertices=120 instances=1 format=26 upper=[512, 0, 64, 0] lower=[0, 512, 0, 64]'
const submit='Arc grid submit window=34 submission=2 queue=graphics end_fence=123 queued=true slot=0 list=10 marker=4 indirect [compute 123abc] kind=2 max=1 stride=12 cs=123abc guest_group=32x1x1 replaced=false fallback=false stores_images=false counted_in_threads=false'
const relay=(ms,n,v)=>at(ms)+' Arc relay waits frames='+n+' total_ms='+v+' sync_ms=0 value_ms=0 stale_ms=0 read_ms=0 run_ms=0 list_limit_ms='+v+' fence_ms=0'
const log=[input,input.replace('slot=0','slot=2'),submit,strip,relay(0,55,4),relay(1000,10,4),relay(2000,30,8),at(2010)+' times between presents over 40 frames:',at(2010)+' submit ahead (LARP_SUBMIT_AHEAD), a frame over 40 frames:'].join('\n')
const run=data=>stripsReport(data,start,start+3000)
test('relay-only passes need no GPU samples and still require complete wait intervals',()=>{
  const data=log.split('\n').filter(line=>line.includes('Arc relay waits')).join('\n')
  const r=relayReport(data,start,start+3000)
  assert.deepEqual(r.means,run(log).means)
  assert.equal(r.n,40)
  assert.equal(r.strip,undefined)
  assert.throws(()=>run(data),/no fenced sample/)
  assert.throws(()=>relayReport(data,start+1100,start+3000),/missing waits/)
  assert.throws(()=>relayReport(data,start,start),/invalid time range/)
})
test('weight matched list waits by frames and keep owner IDs and residuals',()=>{
  const withPhases=log.replaceAll('fence_ms=0','results_ms=0 fence_ms=0')
    .replaceAll(/(\S+) Arc relay waits frames=(\d+)/g,(_,time,n)=>
      time+' Arc list phases frames='+n+' waits=5 pending_ms='+(n==='30'?6:2)+' landing_ms=1 wake_ms=0.6 other_ms=0 unknown_ms=0.3\n'+time+' Arc relay waits frames='+n)
    .replace(strip,strip+' target_id=2')
  const report=run(withPhases)
  assert.equal(report.means.pending_ms,5)
  assert.equal(report.means.outside_ms,0.1)
  assert.equal(report.strip[0].target,'2')
  assert.equal(report.waits,10)
  assert.throws(()=>run(withPhases.replace('phases frames=10','phases frames=30')),/unpaired phase/)
  assert.throws(()=>run(withPhases.replace('target_id=2','target_id=0')),/invalid target/)
  assert.throws(()=>run(withPhases.replace('pending_ms=2','pending_ms=NaN')),/invalid phase/)
})
test('associate FP16 changes with one exact command and preserve invalid samples',()=>{
  const band='Arc HDR bands window=33 list=10 slot=0 invalid=[0, 0, 512, 2] rgb=[Some([0.0, 1.0, 1.0]), Some([1e-6, 0.0, 1e-6]), None, Some([2.0, 0.25, 1.75])]'
  const input=log.replace('format=26','format=10')+'\n'+band
  const r=run(input).strip[0].hdr
  assert.equal(r.rgb[1][0],1e-6)
  assert.equal(r.rgb[2],null)
  assert.equal(r.invalid[3],2)
  assert.throws(()=>run(input.replace('512, 2] rgb','511, 2] rgb')),/invalid HDR/)
  assert.throws(()=>run(log+'\n'+band),/unexpected HDR/)
  assert.throws(()=>run(input+'\n'+band),/duplicate HDR/)
  assert.throws(()=>run(input.replace('slot=0 invalid','slot=1 invalid')),/unmatched HDR/)
})
test('bound changes to their exact draw, weight waiting by complete periods only',()=>{
  const r=run(log)
  assert.deepEqual(r.missing,['33/10/2'])
  assert.deepEqual(r.groups['120-26'].upper,[512,0,64,0])
  assert.equal(r.means.combined_capacity_ms,7)
  assert.equal(r.means.list_limit_ms,undefined)
  const newer=run(log.replaceAll('fence_ms=0','results_ms=0 fence_ms=0'))
  assert.equal(newer.means.list_limit_ms,7)
  assert.equal(newer.means.results_ms,0)
  assert.throws(()=>run(log.replace('list_limit_ms=8 fence','list_limit_ms=8 results_ms=0 fence')),/mixed telemetry formats/)
  assert.equal(r.n,40)
})
test('reject duplicate counts, impossible strip coverage and short-period normalization',()=>{
  assert.throws(()=>run(log+'\n'+strip),/mismatch/)
  assert.throws(()=>run(log.replace('512','513')),/bounds/)
  assert.throws(()=>run(log.replace('frame over 40','frame over 8')),/window mismatch/)
  assert.throws(()=>run(log.replace('sync_ms','unknown')),/invalid relay/)
})
