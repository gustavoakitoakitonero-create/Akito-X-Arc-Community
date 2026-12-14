// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {analyze} from './arc-rgb-stages.mjs'
const base='050005000500',black='000000000000',green='000002000000'
function row(stage,id,tile=base,extra=''){
  return 'Arc RGB rows stage="'+stage+'" clock='+id+' pair='+(stage==='scene'?0:id)+
    ' width=768 height=432 format=10 bad=0 black=0 green=0 short=0 rgb='+tile.repeat(72)+extra+'\n'
}
const triple=(k,t)=>row(k,1)+row(k,2,t)+row(k,3)
test('bracket requires two unique reads and matching submitted list metadata',()=>{
  const order=k=>'Arc RGB order stage="'+k+'" clock=2 pair=2 list=44 prefix=7 recorded=1 submitted=Some(1)\n'
  const log=order('before')+order('input')+(triple('before',green)+triple('input',green)).replaceAll(/pair=2 (.*?)green=0/g,'pair=2 $1green=100')
  const r=analyze(log).bracket
  assert.equal(r.paired,1)
  assert.equal(r.changed,0)
  assert.equal(r.greenBoth,1)
  assert.equal(analyze(log.replace('green=100','green=0')).bracket.changed,1)
  for(const bad of [log+order('before'),log+row('input',2),log.replace('list=44','list=43'),log.replace('Some(1)','None')])
    assert.equal(analyze(bad).bracket.paired,0)
})
test('paired darkness in both, or only in output',()=>{
  const a=analyze(triple('input',black)+triple('output',black))
  assert.deepEqual([a.pairs,a.compared,a.sharedDark,a.outputOnlyDark],[3,1,1,0])
  assert.equal(analyze(triple('input',base)+triple('output',black)).outputOnlyDark,1)
})
test('missing, ambiguous, invalid data and mismatched layouts excluded',()=>{
  const out=triple('output',black)
  for(const s of [row('input',1)+row('input',2),triple('input',base)+row('input',1),
    triple('input',base).replace('bad=0','bad=1'),triple('input',base).replace('format=10','format=28')]){
    assert.equal(analyze(s+out).compared,0)
  }
  assert.throws(()=>analyze(out.replace('rgb=0','rgb=')))
})
test('green scene pulse distinct from dark and no temporal join to scene',()=>{
  const a=analyze(triple('scene',green)+triple('input',black))
  assert.equal(a.summary.scene.green,1)
  assert.equal(a.summary.scene.dark,0)
  assert.equal(a.pairs,0)
  assert.equal(analyze(row('scene',1,green)+row('scene',2,green)+row('scene',3,green)).summary.scene.green,0)
})
test('contiguous dim green band between warm frames, no cross-row wrap',()=>{
  const warm='006000280004',dim='000a00800002'
  const run=start=>analyze(row('input',1,warm)+row('input',2,warm).replace(warm.repeat(72),
    warm.repeat(start)+dim.repeat(4)+warm.repeat(68-start))+row('input',3,warm)).summary.input.tint
  assert.equal(run(5),1)
  assert.equal(run(22),0)
})
test('layout in submission order, ambiguity, and nearby base colors',()=>{
  const line='Arc RGB order stage="input" pair=2 clock=2 list=32 prefix=0 recorded=1 submitted=Some(3)\n'
  const a=analyze(triple('input',black)+line+triple('scene',black))
  assert.equal(a.orders.input.transitions['1->3'],1)
  assert.equal(a.orders.input.withRead,1)
  assert.equal(a.events[0].near[0].dark.length,72)
  assert.equal(a.events[0].binding.submitted,3)
  const b=analyze(triple('input',black)+line+line)
  assert.equal(b.events[0].binding,undefined)
  assert.equal(b.orders.input.ambiguous,1)
  assert.equal(analyze(triple('input',black)+line.replace('Some(3)','None')).orders.input.unresolved,1)
})
