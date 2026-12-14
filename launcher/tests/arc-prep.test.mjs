// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {prepReport} from '../../scripts/arc-prep.mjs'

const start='2026-12-13T00:00:00.000Z'
function frame(ms,dt,gpu){
  const t=new Date(Date.parse(start)+ms).toISOString()
  return t+' INFO host::arc_prep: Arc prep v1 dt_us='+dt*1000+' prep_us=14151 gpu_us='+gpu*1000+' thin_us=123 draws=900 submits=7 lists=204 stages=[0, 1, 10000, 0, 4150, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]\n'+
    t+' WARN larp_gpu::host: hitch: frame interval exceeded threshold dt_ms='+dt+' prep_ms=14.2 gpu_wait_ms='+gpu+' thin_wait_ms=0.1 draws=900 dlssfg_ms=0.0 heapfeed_ms=1 pso_wait_ms=0 making=0'
}
const log=[frame(0,30,0),frame(40,40,0),frame(80,40,1),frame(120,40,8),frame(1000,880,100)].join('\n')
test('explicit first clock checks every pair without relaxing continuity',()=>{
 const delayed=log.replace('.040Z WARN','.047Z WARN')
 assert.throws(()=>prepReport(delayed,start,1),/missing or unordered/)
 const check=data=>prepReport(data,start,1,'prep')
 const r=check(delayed)
 assert.equal(r.maxLagMs,7)
 assert.equal(r.clock,'prep')
 assert.deepEqual(r.all,prepReport(log,start,1).all)
 assert.throws(()=>check(delayed.replace('.040Z INFO','.043Z INFO')),/missing or unordered/)
 assert.throws(()=>check(delayed.replace('Arc prep v1','unknown')),/missing preparation/)
 assert.throws(()=>check(delayed.replace('draws=900','draws=12')),/mismatched/)
 assert.throws(()=>check(delayed.replace('dlssfg_ms=0.0','dlssfg_ms=0.1')),/generation/)
 assert.throws(()=>check(delayed.slice(0,delayed.lastIndexOf('\n'))),/unpaired/)
})
test('prep matches the same intervals and accounts for rounded wait bins',()=>{
 const r=prepReport(log,start,1)
 assert.equal(r.all.count,4)
 assert.equal(r.all.prepMs,14.151)
 assert.equal(r.all.stageMs.watch,10)
 assert.equal(r.all.stageMs.steps,4.15)
 for(const k of ['within','lateBelow1','lateFrom1to8','lateAtLeast8'])assert.equal(r[k].count,1)
})
test('prep rejects unpaired, corrupted or cross-frame records',()=>{
 for(const [s,x] of [['14151','14152'],['4150','4150, 0'],['dt_us=30000','dt_us=30051'],['lists=204','lists=-1'],['Arc prep v1','missing'],['thin_us=123','thin_us=500'],['draws=900','draws=901']])
   assert.throws(()=>prepReport(log.replace(s,x),start,1))
 assert.throws(()=>prepReport(log.split('\n')[0]+'\n'+log,start,1),/unpaired/)
 assert.throws(()=>prepReport(log,start,2),/incomplete/)
})
