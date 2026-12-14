// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {analyze} from '../../scripts/arc-sweep.mjs'

function data(ids=[1,2,3,4,5]){
  return ids.map((shown,i)=>{
    const t=new Date(i*1000).toISOString()
    return t+' INFO Arc display v1 frame='+i+' present=0 interval=1 last_hr=0 stats_hr=0 last='+(i+3)+' shown='+shown+' refresh='+(shown*4)+' sync='+i+' qpc='+i+' cost_ns=2000\n'+
    t+' INFO Arc heap v1 frame='+30*(i+1)+' mode=Verify sends=4 small=300 large=10 copies=24 take_ns=30000000 plan_ns=600 pack_ns=105 send_ns=7 eligible=1 overlap=0 reference_ns=100 different=0 verified=1 sweep_ns=98\n'
  }).join('')
}
function read(s){
  return analyze(s,{logSHA256:createHash('sha256').update(s).digest('hex'),anchorUTC:new Date(0).toISOString(),seconds:4,reachedEnd:true,overall:{samples:4,mean:{dlssfg_ms:0}}})
}
test('DXGI samples separate count advances from incomplete observations',()=>{
  const {display:d,heap}=read(data([1,1,3,4,5]))
  assert.equal(d.dxgiCountRate,1)
  assert.equal(d.repeats,1)
  assert.equal(d.unobservedIds,1)
  assert.equal(d.observations,2)
  assert.equal(d.refreshSteps[4],1)
  assert.equal(heap.msPerInterval.take,1)
  assert.equal(heap.frames,90)
  assert.equal(heap.totals.verified,3)
  assert.equal(heap.allVerified,5)
})
test('counter errors and discontinuities invalidate DXGI rate',()=>{
  for(const log of [data().replace('stats_hr=0','stats_hr=-5'),data([1,3,2,4,5]),data().replace('last=3','last=4'),data().replace('interval=1','interval=0'),data([0,0,0,0,0])]){
    assert.equal(read(log).display.dxgiCountRate,null)
  }
})
test('writer wake samples align with heap blocks and must be monotonic',()=>{
  const log=data().replace(/^(\S+) INFO Arc heap v1 frame=(\d+).*$/gm,(line,t,f)=>
    t+' INFO Arc writers v1 frame='+f+' parks='+f+' success=1 busy_after=2\n'+line)
  assert.equal(read(log).writers.parks,90)
  assert.equal(read(log).writers.stillBusy,0)
  assert.throws(()=>read(log.replace('parks=60','parks=12')))
  assert.throws(()=>read(log.replace('Arc writers v1','ignored')))
})
test('heap agreement includes all complete blocks and rejects lost records',()=>{
  assert.equal(read(data().replace('different=0','different=1')).heap.allDifferent,1)
  for(const s of ['verified=1','frame=60','mode=Verify','plan_ns=600']){
    assert.throws(()=>read(data().replace(s,'')))
  }
  assert.throws(()=>read(data([1,2,3,4])))
})
