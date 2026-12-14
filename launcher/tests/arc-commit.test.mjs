// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {around,aroundGuard,memorySamples} from '../../scripts/arc-commit.mjs'

const csv='utc_ms,elapsed_ms,pid,system_commit_bytes,system_commit_limit_bytes,system_commit_headroom_bytes,private_commit_bytes\n'+
 '1000,1000,4,50,100,50,32\n2000,2000,4,70,105,35,40\n3000,3000,4,99,100,1,47\n'
const meta={pid:4,target:'Core',exe_sha256:'A'.repeat(64),rows:3,complete:false,exit_code:8,requested_s:10}
const incident={firstRemoved:{utc:new Date(2200).toISOString()},at:new Date(3400).toISOString()}
test('guard stops never move a later minimum before the last frame',()=>{
  const rows=memorySamples(csv,meta)
  const at=t=>new Date(t).toISOString()
  const r=aroundGuard(rows,at(1400),at(2800))
  assert.equal(r.reference.headroom_bytes,50)
  assert.equal(r.between_min.headroom_bytes,35)
  assert.equal(r.after_min.headroom_bytes,1)
  assert.equal(r.after_min.delta_private_bytes,15)
  assert.equal(r.after_min.delta_system_bytes,49)
  assert.equal(r.max_sample_gap_ms,1000)
  assert.equal(aroundGuard(rows,at(1400),at(2000)).between_min,null)
  assert.throws(()=>aroundGuard(rows,at(2800),at(1400)))
  assert.throws(()=>aroundGuard(rows,at(1400),at(3200)))
  assert.throws(()=>aroundGuard(rows,'bad',at(2800)))
})
test('separates minimum after first removal from earlier pressure on process exit',()=>{
  const report=around(memorySamples(csv,meta),[incident])
  assert.equal(report.minimum_before.headroom_bytes,35)
  assert.equal(report.minimum_after.headroom_bytes,1)
  assert.equal(report.nearest_before.start_ms,-200)
  const fall=report.largest_fall_before
  assert.deepEqual([fall.headroom_drop_bytes,fall.limit_delta_bytes,fall.system_growth_bytes,fall.private_delta_bytes],[15,5,20,8])
  assert.equal(fall.kernel_paged_delta_bytes,null)
})
test('rejects crossed runs, counter errors, corrupted samples and ambiguous incidents',()=>{
  for (const row of [csv.replace('2000,2000,4','2000,2000,6'),csv.replace('105','104'),csv.replace('2000,','1000,'),csv.replace(',35,',',,')])
    assert.throws(()=>memorySamples(row,meta))
  for (const changes of [{exit_code:7},{complete:true},{target:'Launcher'},{rows:4}])
    assert.throws(()=>memorySamples(csv,{...meta,...changes}))
  for (const incidents of [[],[incident,incident],[{at:incident.at}]])
    assert.throws(()=>around(memorySamples(csv,meta),incidents))
})
test('excludes a commit query crossing the first removal and checks the CSV digest',()=>{
  const fast=csv.replace('utc_ms,','utc_ms,end_utc_ms,kernel_paged_bytes,kernel_nonpaged_bytes,')
    .replace('1000,1000','1000,1001,3,4,1000').replace('2000,2000','2000,2200,3,5,2000')
    .replace('3000,3000','3000,3001,3,4,3000')
  const metadata={...meta,series:'commit',nominal_hz:10,csv_sha256:createHash('sha256').update(fast).digest('hex').toUpperCase()}
  const report=around(memorySamples(fast,metadata),[incident])
  assert.equal(report.ambiguous_samples,1)
  assert.equal(report.minimum_before.headroom_bytes,50)
  assert.equal(report.minimum_after.headroom_bytes,1)
  assert.throws(()=>memorySamples(fast.replace(',47',',40'),metadata))
})
