// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {correlate} from './arc-visual-links.mjs'
const rgb=[1,2,3].map(n=>'Arc RGB rows stage="input" clock='+n+' pair='+n+
  ' width=768 height=432 format=10 bad=0 black=0 green=0 short=0 rgb='+
  (n===2?'000000000000':'050005000500').repeat(72)+'\n').join('')
const order=(stage,list=80,clock=2,state=2)=>'Arc RGB order stage="'+stage+'" pair=2 clock='+clock+' list='+list+' prefix=10 recorded=2 submitted=Some('+state+')\n'
test('a pair must match list and clock, proximity alone is not identity',()=>{
  const input=rgb+order('input')
  const r=correlate(input+order('output'))
  assert.equal(r.inputPairsOnOther,1)
  assert.equal(r.outputRead,0)
  for(const output of [order('output',81),order('output',80,3)]){
    const s=correlate(input+output)
    assert.equal(s.nearby,1)
    assert.equal(s.inputPairsOnOther,0)
  }
})
test('omit duplicates and unresolved submissions',()=>{
  for(const m of [order('output').repeat(2),order('output').replace('Some(2)','None')]){
    assert.equal(correlate(rgb+m).observed,0)
  }
  assert.equal(correlate(rgb+order('output',80,2,3)).other,0)
})
