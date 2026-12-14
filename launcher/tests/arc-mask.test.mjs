// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {maskReport} from '../../scripts/arc-mask.mjs'
import {clusterReport,parseInputs} from '../../scripts/arc-cluster.mjs'
const ps='48e74d16cbfa45e3',key='window=5396 list=9842389813891011001 '
const hdr='Arc HDR order window=5397 submission=80 queue=0 slot=12 list=9842389813891011001\nArc HDR step '+key+'ordinal=3 owner=1 kind="indirect_rt" changed=[[0, 0, 0, 0], [0, 0, 0, 0]] invalid=[0, 0, 0, 0] rgb=['+Array(4).fill('Some([0.1, 0.1, 0.0])').join(', ')+'] pipeline="[vertex abc, pixel '+ps+']"'
const args='Arc args landed '+key+'slot=9 kind=0 rect=GeometryShader stage=abc counted=false enabled=true words=120,1,0 pipeline=[vertex abc, pixel '+ps+']'
const b='Arc light mask binding list=9842389813891011001 ps="'+ps+'" root=2 word=85 matched=true view_format=42 dim=8 mip=0 width=120 height=68 depth=8 format=39 dimension=4 last=Some(192)'
const line='Arc light mask '+key+'slot=9 vertices=120 instances=1 ps='+ps+' word=85 matched=true depth=8 sides=[[2048,0,0,0,2048,2048,2048,77224,0],[6112,6112,0,0,0,0,0,0,0]] occupied='+JSON.stringify([...Array(7).fill(272),144,...Array(22).fill(0)])+' edges=[[0,0,8,252],[8,0,0,0],[0,0,8,399],[8,0,0,0]]'
const text=[b,hdr,line,args].join('\n')
test('distinguish an absent input from an empty one and reject invalid spatial totals',()=>{
  const zero=JSON.stringify(Array(30).fill(0)),cells=JSON.stringify(Array(30).fill(272))
  const s='Arc cluster inputs window=4520 list=18446744073709551614 ordinal=0 maps=[true, true, true] grid=true dims=Some([17, 32]) sides=[[0,0,2048,0,0,0,0],[0,0,6112,0,0,0,0]] tiles='+zero+' gates='+cells+' selected='+zero
  const row=parseInputs(s)
  assert.equal(row.list,'18446744073709551614')
  assert.equal(row.complete,true)
  const unmatched=clusterReport(text+'\n'+s)
  assert.deepEqual(unmatched.unpairedInputs,[row])
  assert.equal(unmatched.rows.length,0)
  assert.ok(unmatched.issues.includes('unpaired lighting inputs'))
  assert.equal(parseInputs(s.replace('Some([17, 32])','None')).complete,false)
  assert.throws(()=>parseInputs(s.replace('6112','6111')),/columns/)
  assert.throws(()=>parseInputs(s.replace('true]','false]')),/unmeasured/)
  assert.throws(()=>parseInputs(s.replace('6112','6113')),/inconsistent lighting/)
})
test('pair compute with later consumers by owner, list and queue, preserving u64 IDs',()=>{
  const sample='Arc cluster volume window=5396 list=812 ordinal=1 pipeline="[compute 11eeb27c2d15980d]" id=17 phase='
  const data=line.slice(line.indexOf(' sides='))
  const first=sample+'0'+data,second=sample+'1'+data
  const order='Arc HDR order window=5397 submission=79 queue=0 slot=32 list=812'
  const owner='Arc cluster consumer list=9842389813891011001 ps="'+ps+'" word=85 id=17'
  const full=[text.replaceAll('depth=8','depth=13'),second,owner,order,first].join('\n')
  const r=clusterReport(full)
  assert.equal(r.rows[0].readers.length,1)
  assert.equal(r.rows[0].readers[0].sameSummary,true)
  for(const change of [owner.replace('id=17','id=19'),order.replace('queue=0','queue=1'),order.replace('submission=79','submission=81')]){
    assert.equal(clusterReport(full.replace(change.includes('consumer')?owner:order,change)).rows[0].readers.length,0)
  }
  assert.equal(clusterReport(full.replace(first,'')).rows.length,0)
  assert.equal(clusterReport(full+'\n'+order).rows.length,0)
  assert.throws(()=>clusterReport(full+'\n'+second),/ambiguous/)
})
test('join staged lighting to actual counts and unique HDR pipeline, keep missing explicit',()=>{
  const r=maskReport(text)
  assert.equal(r.rows[0].paired.ordinal,3)
  assert.equal(r.rows[0].sides[1][1],6112)
  assert.equal(maskReport(text.replace(line,'')).missing.length,1)
  assert.equal(maskReport(text.replace('120,1,0','120,0,0').replace('instances=1','instances=0')).rows[0].active,false)
  assert.equal(maskReport(text.replaceAll('matched=true','matched=false')).rows[0].matched,false)
})
test('reject corrupted coverage or mistaken joins',()=>{
  assert.throws(()=>maskReport(text.replace('144,','145,')),/columns/)
  assert.throws(()=>maskReport(text.replace('6112,6112','6112,6111')),/counts/)
  assert.throws(()=>maskReport(text.replace('word=85','word=86')),/binding/)
  assert.throws(()=>maskReport(text+'\n'+line),/draw/)
})
