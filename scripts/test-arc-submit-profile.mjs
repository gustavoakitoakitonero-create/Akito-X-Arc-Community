// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {profile} from './arc-submit-profile.mjs'
const time=n=>'2026-12-13T12:00:0'+n+'.000000Z '
const line=(n,k,v)=>time(n)+'submit ahead (LARP_SUBMIT_AHEAD), a frame over '+k+' frames: 2.1 title submissions ('+v+' lists) on threads 0.1 ms taking the lists, 3.0 ms waiting at present (0.9), 0.0 at a fence (0.0); on larp-submit-ahead 7.0 ms running them, ...'
const bound=n=>time(n)+'Arc RGB order stage="input"'
const log=[line(0,60,99),bound(1),line(2,60,99),line(3,30,20),time(4)+'Arc: slow list batch on submitting thread total_us=8100 translate_us=800 condvar_us=7290 other_us=10',line(5,90,40),bound(6),line(7,60,99)].join('\n')
test('only complete windows, weighted by frames, slow batches are separate',()=>{
  const r=profile(log)
  assert.equal(r.frames,120)
  assert.equal(r.lists,35)
  assert.equal(r.slowCondvarPct,90)
  assert.equal(r.slowBatches,1)
  assert.equal(r.submitElapsedMs,7)
  assert.equal(r.slowTail,null)
})
test('wake delay is nested and timeout may coincide with completion',()=>{
  const sample=log.replace('other_us=10','other_us=10 claims=1 waits=3 lists=6 timeouts=2 completions=2 post_publish_us=729 max_post_us=700 worker_mask=4294967297')
  assert.deepEqual(profile(sample).slowTail,{batches:1,waits:3,timeouts:2,completions:2,
    postPublishUs:729,maxPostUs:700,workerMask:'0x100000001',pctOfWait:10})
  assert.throws(()=>profile(sample.replace('us=729 max','us=9000 max')))
  assert.throws(()=>profile(sample.replace('timeouts=2','timeouts=4')))
  assert.throws(()=>profile(sample.replace('worker_mask','truncated')))
})
test('reject partial logs and inconsistent timings',()=>{
  assert.throws(()=>profile(bound(1)))
  assert.throws(()=>profile(log.replace('other_us=10','other_us=100')))
})
