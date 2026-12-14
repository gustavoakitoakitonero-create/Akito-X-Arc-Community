// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {flashes} from './arc-blinks.mjs'
const head='frame,title_present,width,height,format,tl,tr,center,bl,br'
const sample=(n,x,i=n,fmt=28)=>[n,i,1920,1080,fmt,...(Array.isArray(x)?x:Array(5).fill(x))].join(',')
const check=(mid,end=8000)=>flashes([head,sample(1,8000),mid,sample(3,end)].join('\r\n'))
test('single dark and bright frames',()=>{
  const dark=check(sample(2,0))
  assert.equal(dark.comparable,1)
  assert.equal(dark.widespread,1)
  assert.equal(dark.events[0].nearBlack,true)
  assert.equal(dark.events[0].falling,5)
  assert.equal(check(sample(2,16500)).events[0].rising,5)
})
test('static, monotonic fade and scene cut do not count',()=>{
  assert.equal(check(sample(2,8000)).events.length,0)
  assert.equal(check(sample(2,4000),0).events.length,0)
  assert.equal(check(sample(2,0),100).events.length,0)
})
test('local contrast and mixed directions are not widespread',()=>{
  const local=check(sample(2,[25500,0,0,8000,25500]))
  assert.equal(local.widespread,0)
  assert.equal(local.events.length,1)
})
test('readback gap, changed layout and nonadjacent IDs are skipped',()=>{
  for(const mid of ['2,2,,,,,,,,',sample(2,0,2,87),sample(2,0,5)]){
    assert.equal(check(mid).comparable,0)
  }
  assert.throws(()=>check(sample(2,25600)))
  assert.throws(()=>check(sample(2,0,2,10)))
  assert.throws(()=>check(sample(4,0)))
})
