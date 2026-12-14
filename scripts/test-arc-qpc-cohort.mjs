// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {cohort} from './arc-qpc-cohort.mjs'
function fixture(flat=false){
  const gap=Array.from({length:3000},(_,i)=>40+(flat?0:(i%2?-1:1)*((i>>1)**2%19)))
  const base=['frame,interval_us,draws,present_us,fg_us,prep_us,pre_prep_us,gpu_wait_us,worker_wait_us,reflex_us,pacer_us,heapfeed_us,pso_wait_us',
    ...gap.map((n,i)=>[i+1,n*1000,3000,110,0,200,100,0,100,0,0,0,0].join(','))].join('\n')
  const all=[40,40,...gap,40,40]
  let q=0
  const rows=all.map((n,i)=>[10,q+=n*1000,0,all[i+1]??40,5,31,n,0].join(','))
  const pm=['# pid,9','# begin,0,0,10000000,1000000',
    'chain,qpc,frame_type,display_ms,until_display_ms,gpu_busy_ms,between_ms,dropped',...rows,
    '# end,'+q+','+q+','+(q*10+15000000)+',1000000'].join('\n')
  return {pm,base}
}
test('one exact relative cohort despite an independent UTC jump',()=>{
  const {pm,base}=fixture()
  const r=cohort(pm,base,9)
  assert.equal(r.shown,3000)
  assert.equal(r.index,2)
  assert.equal(r.utcSkewMs,500)
  assert.equal(r.rateByHolds,25)
  assert.equal(r.unclassified,3000)
})
test('reject weak alignment, wrong PID, missing data, bad holds and FG',()=>{
  const {pm,base}=fixture(),f=fixture(true)
  assert.throws(()=>cohort(f.pm,f.base,9),/ambiguous/)
  assert.throws(()=>cohort(pm,base,8),/pid/)
  assert.throws(()=>cohort(pm.replace('10,120000,0,40','10,120000,0,35'),base,9),/display order/)
  assert.throws(()=>cohort(pm.replace('10,120000','10,123000'),base,9),/present gap/)
  assert.throws(()=>cohort(pm,base.replace(',110,0,',',110,1,'),9),/FG/)
  assert.throws(()=>cohort(pm,base.split('\n').slice(0,-1).join('\n'),9),/incomplete/)
})
