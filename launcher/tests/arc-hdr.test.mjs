// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {orderedSteps} from '../../scripts/arc-hdr.mjs'
const u='18446744073709551610',v='18446744073709551611'
const order=(id,slot)=>'Arc HDR order window=5397 submission=903 queue=0 slot='+slot+' list='+id
const step=(id,a,b)=>'Arc HDR step window=5396 list='+id+' ordinal=0 owner=1 kind="dispatch" changed=[[1, 1, 0, 0], [0, 0, 0, 0]] invalid=[0, 0, 0, 0] rgb=[Some(['+a+', '+b+', 0.5]), Some([1.0, 0.0, 1.0]), Some([0.0, 0.0, 0.0]), Some([0.0, 0.0, 0.0])] pipeline="[compute abc]"'
test('join by full list ID, sort by submission slot, preserve uncovered changes',()=>{
  const r=orderedSteps([step(v,1,0),order(v,8),order(u,7),step(u,0,0.5)].join('\n'))
  assert.deepEqual(r.rows.map(x=>x.list),[u,v])
  assert.deepEqual(r.rows.map(x=>x.gap),[null,true])
  assert.equal(r.rows[0].record,'5396')
  assert.equal(r.rows[0].present,'5397')
})
test('exclude unknown or multiply submitted lists and reject invalid counts',()=>{
  const ambiguous=[step(u,0,1),order(u,0),order(u,1),step(v,0,1)].join('\n')
  assert.equal(orderedSteps(ambiguous).skipped.length,2)
  assert.throws(()=>orderedSteps(step(v,0,1).replace('1, 1, 0, 0','1, 1, 2, 0')),/counts/)
  assert.throws(()=>orderedSteps([order(u,1),step(u,0,1),step(u,1,0)].join('\n')),/duplicate/)
})
