// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {gridReport,gridPrefix,compareGrids} from '../../scripts/arc-submissions.mjs'

const prefix='INFO Arc grid submit window=4290 submission=96 queue=graphics end_fence=987654321012345678 queued=true slot=0 list=42 marker='
const suffix=' cs=aabbccdd guest_group=8x8x1 replaced=false fallback=false stores_images=true counted_in_threads=false'
const d=prefix+'3 dispatch [compute aabbccdd] groups=35x20x1 base=0'+suffix
const i=prefix+'4 indirect [compute aabbccdd] kind=2 max=175 stride=12'+suffix
test('compare only matching direct grids on every common window',()=>{
  const pair=line=>gridReport(line+'\n'+line.replace('window=4290','window=4520').replace('submission=96','submission=97'))
  const other=d.replace('35x20','30x17')
  assert.equal(compareGrids(pair(d),pair(other)).full.length,1)
  assert.equal(compareGrids(pair(d),pair(other.replace('replaced=false','replaced=true'))).full.length,0)
  assert.equal(compareGrids(pair(i),pair(i.replace('max=175','max=128'))).quarterCeil.length,0)
  assert.throws(()=>compareGrids(pair(d),gridReport(other)))
})

test('submission markers distinguish dispatched groups from indirect limits',()=>{
  const {windows,rows}=gridReport([d,i].join('\r\n'))
  assert.deepEqual(windows[4290],{direct:1,indirect:1})
  assert.equal(rows[0].total,700)
  assert.equal(rows[0].endFence,'987654321012345678')
  assert.equal(rows[1].maxRecords,175)
  assert.equal(rows[1].groups,undefined)
  assert.equal(rows[1].total,undefined)
})
test('invalid or incomplete samples cannot establish coverage',()=>{
  for(const data of ['',d+'\n'+d,d.replace('cs=aabbccdd','cs=00'),i.replace('kind=2','kind=10'),d+'\nArc dispatch window truncated',d.replace('35x','65536x')]){
    assert.throws(()=>gridReport(data))
  }
})
test('only an explicitly requested ordered prefix survives a full journal',()=>{
  const last=i.replace('window=4290','window=4520')
  const cut='\nArc dispatch window truncated'
  const sample=gridPrefix(d+'\n'+last+cut)
  assert.equal(sample.discarded,4520)
  assert.equal(sample.rows.length,1)
  assert.deepEqual(Object.keys(sample.windows),['4290'])
  assert.throws(()=>gridPrefix(last+'\n'+d+cut))
  assert.throws(()=>gridPrefix(last+cut))
  assert.throws(()=>gridPrefix(last+cut+'\n'+d))
})
