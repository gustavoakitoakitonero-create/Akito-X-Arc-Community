import {test} from 'node:test'
import assert from 'node:assert/strict'
import {correlateStalls} from '../../scripts/arc-stalls.mjs'
const point='2026-12-12T10:00:00.500Z Arc: frame stalled, queue sample frame=17 stalled_ms=500 signalled=[9007199254740993, 10] completed=[9007199254740993, 10] removed=false lists=Some(0) settling=Some(false)'
const end='2026-12-12T10:00:01.000Z host: hitch: frame interval exceeded threshold dt_ms=900.4 dlssfg_ms=0.0 thin_wait_ms=73.3 draws=321'
const row=(x,y=end)=>correlateStalls(x+'\n'+y).samples[0]
test('submitter time is split once, with ambiguous windows left unassigned',()=>{
  const line='2026-12-12T10:00:00.940Z INFO larp_gpu::list::thin: Arc: slow list batch on submitting thread total_us=12000 translate_us=7000 condvar_us=4950 other_us=50 claims=2 waits=1 lists=8'
  const [batch]=correlateStalls(line+'\n'+end).batches
  assert.equal(batch.within,end.split(' ')[0])
  assert.equal(batch.translate_us,7000)
  assert.equal(correlateStalls(line).batches[0].within,null)
  assert.equal(correlateStalls(line+'\n'+end+'\n'+end).batches[0].within,null)
  assert.throws(()=>correlateStalls(line.replace('4950','4951')))
})
test('sampled fences preserve 64 bits and distinguish a busy lock',()=>{
  assert.equal(row(point).interval.draws,321)
  assert.equal(row(point).state,'caught_up')
  assert.equal(row(point.replace('completed=[9007199254740993','completed=[9007199254740992')).state,'outstanding')
  assert.equal(row(point.replace('lists=Some(0)','lists=None')).state,'inconclusive')
})
test('no causal attribution across gaps or removal',()=>{
  const lost=point.replace('completed=[9007199254740993','completed=[18446744073709551615')
  assert.throws(()=>row(lost))
  const terminal=row(lost.replace('removed=false','removed=true'),'')
  assert.equal(terminal.state,'removed')
  assert.equal(terminal.interval,null)
  assert.equal(row(point,end.replace('900.4','500.1')).interval,null)
  assert.equal(row(point,end+'\n'+end).interval,null)
  assert.throws(()=>row(point,end.replace('dlssfg_ms=0.0','dlssfg_ms=1')))
})
