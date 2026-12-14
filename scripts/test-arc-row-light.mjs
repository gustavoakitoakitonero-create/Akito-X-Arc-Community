// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {bands,header} from './arc-row-light.mjs'
function fixture(transform){
 const ref=['frame,title_present,width,height,format,tl,tr,center,bl,br'],wide=[header]
 for(let i=0;i<5;i++){
    const prefix=[i+1,20+i,1920,1080,28]
    const row=Array(72).fill(9500)
    transform(i,row)
    wide.push([...prefix,...row].join(','))
    ref.push([...prefix,...Array(5).fill(9500)].join(','))
 }
 return [wide.join('\n'),ref.join('\n')]
}
test('illumination reaches two bottom rows with no sparse hit',()=>{
 const r=bands(...fixture((i,row)=>{if(i===2)row.fill(15200,24)}))
 assert.equal(r.compared,3)
 assert.equal(r.uniqueTitles,1)
 assert.deepEqual(r.candidates[0].spans,[0,24,24])
 assert.equal(r.candidates[0].legacyHit,false)
})
test('isolated highlight, uniform fade and sustained change do not count as broad pulses',()=>{
 for(const update of [
  (i,r)=>{if(i===2)r.fill(17900,0,4)},
  (i,r)=>r.fill(1500+i*5000),
  (i,r)=>{if(i>=2)r.fill(18000)}
 ])assert.equal(bands(...fixture(update)).uniqueTitles,0)
})
test('dark streaks and row boundary',()=>{
 const r=bands(...fixture((i,row)=>{if(i===2)row.fill(0,8,16)}))
 assert.equal(r.candidates[0].dir,-1)
 assert.equal(bands(...fixture((i,row)=>{if(i===2)row.fill(0,20,28)})).uniqueTitles,0)
})
test('do not join across dropped or mislabelled samples',()=>{
 const [wide,ref]=fixture((i,row)=>{if(i===2)row.fill(20000)})
 assert.throws(()=>bands(wide.replace('3,22,','3,25,'),ref),/identity/)
 assert.throws(()=>bands(wide.replace('3,22,1920','3,22,1280'),ref),/layout/)
 const missing=wide.split('\n')
 missing[2]='2,21'+','.repeat(75)
 assert.equal(bands(missing.join('\n'),ref).uniqueTitles,0)
})
