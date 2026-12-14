// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {rectStats} from '../../scripts/arc-rect-stats.mjs'

const k='window=5396 list=18446744073709551614 slot=0'
const args='Arc args landed '+k+' kind=0 rect=GeometryShader stage=abc counted=false enabled=true words=3,2,0 pipeline=[vertex abc]'
const probe='Arc tiles landed '+k+' stage="abc" count=2 verified=true dims=Some((960.0, 544.0))'
const query='Arc rect counters '+k+' ia=6 primitives=2 vs=6 gs=2 emitted=4 clip_in=4 clip_out=4 ps=2100'
const log=[args,probe,query].join('\n')
test('keep unobserved class apart from actual measured invocations and preserve list IDs',()=>{
  const r=rectStats(log+'\n'+args.replace('slot=0','slot=37'))
  assert.equal(r.argumentInstances,4)
  assert.equal(r.total.n,2)
  assert.equal(r.total.ps,2100)
  assert.equal(r.rows[0].psPerTile,1050)
  assert.equal(r.unmeasured[0].id,'5396/18446744073709551614/37')
  assert.equal(rectStats(log.replace('verified=true','verified=false')).total.n,0)
  assert.equal(rectStats(args).total.n,0)
})
test('reject ambiguous or inconsistent counter joins',()=>{
  assert.throws(()=>rectStats(log+'\n'+query),/duplicate/)
  assert.throws(()=>rectStats(log.replace('count=2','count=1')),/mismatch/)
  assert.throws(()=>rectStats(log.replace('stage="abc"','stage="def"')),/mismatch/)
  assert.throws(()=>rectStats(log.replace('slot=0','slot=2')),/unmatched/)
  assert.throws(()=>rectStats(log.replace('ps=2100','ps=-1')),/invalid/)
})
