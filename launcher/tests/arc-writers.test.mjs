// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {writerReport} from '../../scripts/arc-writers.mjs'

const cs='1234567890abcdef',read='11eeb27c2d15980d'
const src='window=4520 list=85',target='window=4520 list=86'
const resource='id=18446744073709551613 offset=256 len=848640'
const view='Arc writer view '+src+' cs="'+cs+'" uav=true valid=true '+resource
const reader='Arc writer view '+target+' cs="'+read+'" user=4 slot=35 fmt=42 uav=false valid=true '+resource
const submit='Arc grid submit window=4521 submission=44 queue=graphics queued=true slot=10 list=85 marker=12 cs='+cs+' replaced=false fallback=false'
const readSubmit=submit.replace(cs,read).replace('list=85','list=86').replace('slot=10','slot=11')
const zeros=JSON.stringify(Array(30).fill(0))
const inputs='Arc cluster inputs '+target+' ordinal=2 maps=[true,true,true] grid=true dims=Some([17,32]) sides=[[0,0,0,0,0,0,0],[0,0,0,0,0,0,0]] tiles='+zeros+' gates='+zeros+' selected='+zeros
const stats=JSON.stringify(Array(7).fill([0,32,32,0]))
const pair='Arc writer samples '+src+' ordinal=0 pipeline="[compute '+cs+']" '+resource+' tiles=[0,63,126,127,128,255,509] stats='+stats
const copy='Arc writer copy window=4520 list=22 src=2 at=1 dst=18446744073709551613 into=255 len=2'
const trace=[readSubmit,view,inputs,reader,pair,submit,copy].join('\n')
const row=s=>writerReport(s).rows[0]
test('join live views by exact shadow and range, keep recording and submission clocks separate',()=>{
  const r=writerReport(trace)
  assert.deepEqual(r.issues,[])
  const [c]=r.rows[0].candidates
  assert.equal(c.position,'before')
  assert.equal(c.exact,true)
  assert.equal(c.pair.stats[3][2],32)
  assert.equal(r.rows[0].writes.length,1)
  assert.equal(row(trace.replace('len=2','len=1')).writes.length,0)
  assert.equal(row(trace.replace(view,view.replace('613 ','614 '))).candidates.length,0)
  assert.equal(row(trace.replace(view,view.replace('offset=256','offset=848896'))).candidates.length,0)
  const partial=row(trace.replace(view,view.replace('offset=256','offset=128'))).candidates[0]
  assert.equal(partial.exact,false)
  assert.equal(partial.pair,null)
})
test('do not give credit to ambiguous or unordered binds, missing data, or invalid changes',()=>{
  for(const s of [trace+'\n'+submit,trace.replace(submit,''),trace.replace(submit,submit.replace('graphics','compute'))]){
    assert.equal(row(s).candidates[0].position,'unknown')
  }
  assert.equal(row(trace+'\n'+pair).candidates[0].pair,null)
  assert.equal(row(trace.replace('slot=10','slot=12')).candidates[0].position,'after')
  assert.equal(writerReport(trace.replace(inputs,'')).issues.length,1)
  assert.throws(()=>writerReport(trace.replace('0,32,32,0','0,32,0,0')),/inconsistent/)
})
test('order observations inside a single clear, reject duplicate ordinals and flag unexplained changes',()=>{
  const clear='a7eeed0646be1ab7',last='7c90a988167650a1'
  const record=(label,i,v)=>'Arc writer bracket '+src+' ordinal='+i+' label="'+label+'" '+resource+' tiles=[0,63,126,127,128,255,509] stats='+JSON.stringify(Array(7).fill(v))
  const a=record('draw 3x1',1,[32,8,24,0])
  const b=record('dispatch [compute '+last+']',2,[8,8,0,0])
  const end=pair.replace(cs,last).replace('ordinal=0','ordinal=3').replace('613 ','614 ')
  const t=[trace.replaceAll(cs,clear).replace('uav=true','slot=0 uav=true'),end,b,a,submit.replace(cs,last).replace('marker=12','marker=15')].join('\n')
  assert.deepEqual(writerReport(t).issues,[])
  assert.equal(row(t).candidates[0].steps[0].label,'draw 3x1')
  assert.throws(()=>writerReport(t+'\n'+a),/duplicate/)
  assert.match(writerReport(t.replace(a,'')).issues[0],/unobserved change/)
  assert.match(writerReport(t.replace(end,'')).issues[0],/unverified bracket end/)
})
test('distinguish a private raw descriptor from a reused shared one',()=>{
  const orig='Arc grid PS binding list=85 slot=4 word=25 '+resource+' format=42 elements=212160 valid=true'
  const raw='Arc grid PS raw view list=85 slot=4 id=18446744073709551613 index=56'
  const t=[trace,orig,raw].join('\n')
  assert.equal(row(t).candidates[0].raw[0].index,'56')
  assert.deepEqual(writerReport(t).issues,[])
  for(const s of [t.replace('index=56','index=25'),t.replace('format=42','format=39'),t+'\n'+orig+'\n'+raw]){
    assert.match(writerReport(s).issues[0],/inconsistent private/)
  }
})
