// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {tileViews} from '../../scripts/arc-uav.mjs'
const k='window=5396 list=18446744073709551614 slot=0'
const args='Arc args landed '+k+' kind=0 rect=GeometryShader stage=abc counted=false enabled=true words=3,2,0 pipeline=[vertex abc]'
const probe='Arc tiles landed '+k+' stage="abc" count=2 verified=true dims=Some((960.0, 544.0))'
const query='Arc rect counters '+k+' ia=6 primitives=2 vs=6 gs=2 emitted=4 clip_in=4 clip_out=4 ps=2100'
const view='Arc tile views '+k+' instances=2 bound=1 sampled=1 overflow=false'
const band='Arc tile UAV '+k+' owner=1 format=10 width=960 height=544 upper=[512, 0, 64, 0] lower=[0, 512, 0, 64] invalid=[0, 0, 0, 0] rgb=Some([Some([0.0, 2.0, 2.0]), Some([1e-6, 0.0, 1e-6]), Some([0.0, 0.0, 0.0]), Some([0.0, 2.0, 2.0])])'
const log=[view,band,query,probe,args].join('\n')
test('cover six bound owners and validate raw byte changes per side',()=>{
  const black=Array(12).fill(0),red=black.slice()
  red[4]=red[8]=512*255
  const bytes=band.replace('format=10','format=27').split(' rgb=')[0]+' rgb=None raw=Some('+JSON.stringify([red,black,black,red])+')'
  const six=log.replace('bound=1 sampled=1','bound=6 sampled=6').replace(band,
    Array.from({length:6},(_,i)=>bytes.replace('owner=1','owner='+(1+i))).join('\n'))
  const result=tileViews(six)
  assert.deepEqual(result.partial,[])
  assert.equal(result.rows[0].bands[5].raw[3][8],130560)
  assert.throws(()=>tileViews(six.replace('130560,0,0,0]','0,0,0,0]')),/inconsistent raw/)
  assert.throws(()=>tileViews(six.replace('bound=6','bound=13')),/inconsistent view/)
})
test('join exact UAV observations, retain owner and distinguish missing from unchanged',()=>{
  const r=tileViews(log+'\n'+log.replace(band,'').replaceAll('slot=0','slot=2'))
  assert.equal(r.rows[0].ps,2100)
  assert.deepEqual(r.owners[0].changes,[512,0,0,512])
  assert.deepEqual(r.partial,['5396/18446744073709551614/2'])
  assert.equal(r.rows[0].bands[0].rgb[1][0],1e-6)
  const empty=tileViews(log.replace(band,'').replace('bound=1 sampled=1','bound=0 sampled=0'))
  assert.equal(empty.owners.length,0)
  assert.equal(empty.partial.length,1)
})
test('reject incorrect argument counts, duplicate owners and mismatched formats',()=>{
  assert.throws(()=>tileViews(log.replace('instances=2','instances=3')),/inconsistent/)
  assert.throws(()=>tileViews(log+'\n'+band),/duplicate/)
  assert.throws(()=>tileViews(log.replace('format=10','format=28')),/non-FP16/)
  assert.throws(()=>tileViews(log.replace('512, 0, 64','513, 0, 64')),/band/)
  assert.throws(()=>tileViews(log.replace('0, 512, 0, 64','0, 512, 1, 64')),/edge/)
})
