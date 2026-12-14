// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {loadBands} from '../../scripts/arc-load.mjs'
test('explicit producer window rejects missing samples and excludes the next second',()=>{
  const start='2026-12-12T10:00:10Z'
  const rows=[row(10,2,100),row(11,7,1000),row(12,0,1000)]
  const run=lines=>loadBands(lines.join('\n'),2,start)
  const x=run(rows)
  assert.equal(x.budget.producerFPS,1.818)
  assert.equal(x.budget.low1,1)
  assert.equal(x.budget.zeroDraws,0)
  assert.equal(x.budget.overBudget30.dt_ms,2)
  assert.equal(x.budget.overBudget30.gpu_wait_ms,0)
  assert.throws(()=>run(rows.slice(0,2)),/incomplete/)
  assert.throws(()=>run([rows[0],rows[2]]),/missing/)
  assert.throws(()=>run([row(11,1,100),rows[2]]),/missing/)
})
const row=(time,draws,dt)=>'2026-12-12T10:00:'+time+'.000Z WARN larp_gpu::host: hitch: frame interval exceeded threshold dt_ms='+dt+' draws='+draws+' dlssfg_ms=0.0 prep_ms=15.1 gpu_wait_ms=1.0 thin_wait_ms=4.2 heapfeed_ms=1.2 pso_wait_ms=0.1 making=1'
test('clock and GPU waits overlap without charging late intervals twice',()=>{
  const start='2026-12-12T10:00:10Z'
  const data=[[0,40,0,0],[30,30,1,1],[80,50,10,8],[1000,920,1,1]]
    .map(([ms,dt,g,w])=>row(10,5,dt).replace(start.slice(0,-1)+'.000Z',new Date(Date.parse(start)+ms).toISOString())
      .replace('gpu_wait_ms=1.0','gpu_wait_ms='+g)+' frame_wait_ms='+w).join('\n')
  const p=loadBands(data,1,start,'pace').pace30
  assert.equal(p.host_ge8_clock_ge8.excessMs,16.667)
  assert.equal(p.host_lt1_clock_lt1.late,1)
  assert.equal(p.host_1to8_clock_1to8.prep_ms,null)
  assert.equal(Object.values(p).reduce((n,g)=>n+g.count,0),3)
  assert.throws(()=>loadBands(data.replace('frame_wait_ms=0',''),1,start,'pace'),/scheduled/)
  assert.throws(()=>loadBands(data,1,undefined,'pace'),/explicit/)
})
test('bands use first heavy sample, half-open windows and explicit end coverage',()=>{
  const log=[row(11,3999,300),row(12,4000,25),row(13,5999,40),row(14,6000,180),row(42,8000,500)].join('\n')
  const x=loadBands(log)
  assert.equal(x.reachedEnd,true)
  assert.equal(x.overall.samples,3)
  assert.deepEqual(x.overall.writerWaitMs,{p50:1.2,p95:1.2,p99:1.2,max:1.2,atLeast1:3,atLeast4:0})
  assert.equal(x.bands[4000].p95,40)
  assert.equal(x.bands[6000].over100,1)
  assert.equal(x.overall.slowestPercent.dt_ms,180)
  assert.equal(loadBands(log,60).reachedEnd,false)
  assert.throws(()=>loadBands(log.replace('dlssfg_ms=0','dlssfg_ms=1')))
  assert.throws(()=>loadBands(log.replace('making=1','')))
  assert.throws(()=>loadBands(row(14,2000,33)))
})
test('group missed frames once by relay wait, even with overlapping preparation',()=>{
  const start='2026-12-12T10:00:10Z'
  const events=[[0,40,0],[40,40,0.9],[90,50,1],[150,60,8],[180,30,9],[1000,820,8]]
  const log=events.map(([ms,dt,wait])=>row(10,ms,dt)
    .replace(start.slice(0,-1)+'.000Z',new Date(Date.parse(start)+ms).toISOString())
    .replace('gpu_wait_ms=1.0','gpu_wait_ms='+wait)).join('\n')
  const {budget}=loadBands(log,1,start)
  const bins=budget.missed30ByGpuWait
  assert.equal(bins.below1.count,2)
  assert.equal(bins.below1.excessMs,13.333)
  assert.equal(bins.below1.draws,20)
  assert.equal(bins.below1.gpu_wait_ms,0.45)
  assert.equal(bins.from1to8.count,1)
  assert.equal(bins.atLeast8.count,1)
  assert.equal(bins.atLeast8.excessMs,26.667)
  assert.equal(Object.values(bins).reduce((n,b)=>n+b.count,0),budget.overBudget30.dt_ms)
})
test('0.1% low measures the mean of the longest intervals, including a partial tail',()=>{
  const start='2026-12-12T10:00:10Z'
  const t=Date.parse(start)
  let ms=0
  const data=[100,50,...Array(1185).fill(10),10].map(dt=>{
    ms+=dt
    return row(10,77,dt).replace('2026-12-12T10:00:10.000Z',new Date(t+ms).toISOString())
  })
  const {budget}=loadBands(data.join('\n'),12,start)
  assert.equal(budget.worstFrameMs,100)
  assert.equal(budget.tailCount1,12)
  assert.equal(budget.tailCountPointOne,2)
  assert.equal(budget.lowPointOne,13.333)
  assert.equal(budget.low1,48)
})
