// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {match} from './arc-load-match.mjs'
const sample=(draws,dispatches,ms,n)=>Array.from({length:n},()=>({draws,dispatches,ms}))
test('same per-load costs yield same rate with different scene weights',()=>{
 const a=[...sample(100,200,20,60),...sample(1300,1000,40,20)]
 const b=[...sample(100,200,20,30),...sample(1300,1000,40,90)]
 const r=match(a,b)
 assert.equal(r.mass,50)
 assert.equal(r.groups,2)
 assert.equal(r.a.ms,28)
 assert.deepEqual(r.a,r.b)
 assert.equal(r.coverageA,.625)
 assert.equal(r.coverageB,.4167)
})
test('rare and non-overlapping dispatch bands cannot inflate common support',()=>{
 const a=sample(500,999,20,30)
 assert.throws(()=>match(a,sample(500,1000,12,30)),/shared/)
 assert.throws(()=>match(a,sample(500,999,12,14)),/shared/)
 assert.equal(match(a,sample(500,950,16,15)).b.rate,62.5)
 assert.throws(()=>match(a,a,0),/invalid/)
})
