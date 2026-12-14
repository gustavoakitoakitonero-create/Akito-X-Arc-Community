// SPDX-License-Identifier: GPL-3.0-or-later
import assert from 'node:assert/strict'
import test from 'node:test'
import {cardTimes} from '../../scripts/arc-card-times.mjs'
import {compareWork} from '../../scripts/arc-card-delta.mjs'

const at=s=>'2026-12-13T01:14:'+String(s).padStart(2,'0')+'.000Z'
function report(s,n,g,c,zone,ps='') {
  return at(s)+" INFO larp_gpu::cardzones: the card's time by what ran (LARP_CARD_TIMES), per frame over "+n+
    " frames: graphics queue "+g+".00 ms in 12 kinds, compute queue "+c+".00 ms in 2 kinds, 0.1 marks not taken (list full); the heaviest as ms a frame (stretches a frame, the longest stretch in ms): "+
    zone+"; the draws of all pipelines by their last stage's program (the pixel program where there is one), the heaviest thirty of "+(ps?1:0)+" as ms a frame: "+ps
}
const a='compute a 2.000 (1.0, 3.000)'
const lines=[report(0,1,2,1,a),report(5,40,50,20,a),report(10,30,10,6,a+'; compute a (compute queue) 3.000 (1.0, 4.000); between lists 4.000 (9.0, 2.000)','pixel f 2.000'),
  report(15,90,20,4,'compute a 4.000 (1.0, 5.000)'),report(20,100,99,50,a)]
test('only complete periods, weighted by frame count, separate gaps, queue and last stage',()=>{
  const r=cardTimes(lines.join('\r\n'),at(1),at(18))
  assert.deepEqual(r.covered,[at(5),at(15)])
  assert.equal(r.frames,120)
  assert.equal(r.graphicsMs,17.5)
  assert.equal(r.computeMs,4.5)
  assert.equal(r.missedPerFrame,.1)
  assert.equal(r.work.length,2)
  assert.equal(r.work[0].reportedContributionMs,3.5)
  assert.equal(r.work[0].longest,5)
  assert.equal(r.work[1].queue,'compute')
  assert.equal(r.work[1].visibleShare,.25)
  assert.equal(r.work[1].whenListedMs,3)
  assert.equal(r.lastStage[0].reportedContributionMs,.5)
  assert.equal(r.interval[0].name,'between lists')
  assert.equal(r.executeCpuMs,null)
  assert.equal(r.periods[0].readbackEstimateMs,null)
})
test('only correlate host calls in the same report, without adding them to GPU work',()=>{
  const calls=at(5)+" INFO larp_gpu::framewaits: the title's frame in the layer (LARP_CARD_TIMES), per frame over 40 frames: its calls as ms inside (calls a frame, the longest in ms): ExecuteCommandLists 43.12 (8.0, 34.11)"
  const run=x=>cardTimes([lines[0],lines[1],x].join('\n'),at(0),at(5))
  assert.equal(run(calls).executeCpuMs,43.12)
  assert.equal(run(calls).graphicsMs,50)
  assert.equal(run(calls.replace('40 frames','41 frames')).executeCpuMs,null)
  assert.equal(run(calls.replace(at(5),at(7))).executeCpuMs,null)
})
test('reject truncated, duplicate or unordered data and windows without a complete interval',()=>{
  const run=l=>cardTimes(l.join('\n'),at(0),at(20))
  assert.throws(()=>run([lines[1],lines[0]]),/unordered/)
  assert.throws(()=>run([lines[1],lines[2].slice(0,-6)]),/invalid/)
  assert.throws(()=>run([lines[0],report(5,1,1,1,a+'; '+a)]),/duplicate/)
  assert.throws(()=>run([lines[0]]),/no complete/)
  assert.throws(()=>cardTimes('',at(2),at(2)),/invalid/)
})
test('dense and light comparisons weight stretches and keep omitted ranks unknown',()=>{
  const logs=[
    report(0,20,1,0,'compute A 1.000 (1.0, 1.000)'),
    report(5,20,9,0,'compute A 4.000 (3.0, 2.000); compute B 3.000 (4.0, 1.000)'),
    report(10,60,8,0,'compute A 2.000 (1.0, 2.000)'),
    report(15,30,4,0,'compute A 1.000 (1.0, 1.000)')]
  const complete=logs.join('\n').replaceAll('0.1 marks','0.0 marks')
  const run=x=>compareWork(x,at(0),at(10),at(10),at(15))
  const r=run(complete)
  assert.equal(r.matched.length,1)
  assert.equal(r.matched[0].delta,1.5)
  assert.equal(r.matched[0].dense.stretches,1.5)
  assert.equal(r.matched[0].dense.usPerStretch,1666.6667)
  assert.equal(r.partial[0].dense.coverage,.25)
  assert.equal(r.partial[0].light,null)
  assert.throws(()=>run(logs.join('\n')),/truncated/)
  assert.throws(()=>compareWork(complete,at(0),at(10),at(5),at(15)),/overlap/)
})
