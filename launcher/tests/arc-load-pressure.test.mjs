// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {pressureProfile} from '../../scripts/arc-load-pressure.mjs'

const g=2**30
function row(ms,used,proc,limit=32){
  return {start:10000+ms,end:10000+ms+1,used:used*g,private:proc*g,limit:limit*g,free:(limit-used)*g}
}
test('includes starting private allocation once and separates competing commit',()=>{
  const r=pressureProfile([row(0,10,1),row(1000,13,3),row(2001,26,15),row(3000,20,12)])
  assert.equal(r.firstBelow8Ms,2001)
  assert.equal(r.maxObservedGrowthMiB,17*1024)
  assert.equal(r.otherGrowthMiB,2048)
  assert.equal(r.leading[1].privateDeltaMiB,12*1024)
  assert.equal(r.leading[1].usedDeltaMiB,13*1024)
  assert.equal(r.covers120,false)
})
test('a change in limit does not count as negative memory use or hide a short gap',()=>{
  const r=pressureProfile([row(0,10,1),row(20000,26,17),row(130001,27,18,40)])
  assert.equal(r.peakMs,20000)
  assert.equal(r.maxObservedGrowthMiB,18*1024)
  assert.equal(r.marginAtPeakMiB,6144)
  assert.equal(r.leading[1],null)
  assert.equal(r.worstGapMs,110000)
  assert.throws(()=>pressureProfile([]))
  assert.throws(()=>pressureProfile([row(0,2,3)]))
})
