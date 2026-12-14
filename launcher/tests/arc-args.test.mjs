// SPDX-License-Identifier: GPL-3.0-or-later
import test from 'node:test'
import assert from 'node:assert/strict'
import {argsReport,decode} from '../../scripts/arc-args.mjs'
const row='window=32 list=10 slot=0 kind=2 rect=None stage=123abc counted=false enabled=true words=30,17,1 pipeline=[compute 123abc]'
const landed='Arc args landed '+row
const submit='Arc grid submit window=33 submission=2 queue=graphics end_fence=123 queued=true slot=0 list=10 marker=4 indirect [compute 123abc] kind=2 max=1 stride=12 cs=123abc guest_group=32x1x1 replaced=false fallback=false stores_images=false counted_in_threads=false'

test('fenced dimensions and submit clock are separate',()=>{
  const [x]=argsReport([landed,submit].join('\n')).rows
  assert.equal(x.record,32)
  assert.equal(x.uniqueMarker.window,33)
  assert.equal(x.groups,510)
  const r=argsReport([landed,submit,submit.replace('marker=4','marker=5')].join('\n'))
  assert.equal(r.rows[0].uniqueMarker,undefined)
  assert.throws(()=>argsReport([submit,landed,landed].join('\n')),/replay/)
})
test('respect count suppression and dispatch bounds',()=>{
  assert.throws(()=>decode(row.replace('30,17','65536,17')))
  assert.throws(()=>decode(row.replace('enabled=true','enabled=false')))
  const zero=row.replace('false enabled=true','true enabled=false').replace('30,17,1','0,0,0')
  assert.equal(decode(zero).groups,0)
  assert.equal(decode(zero).enabled,false)
})
test('distinguish triangle expansion, geometry stage and unsupported topology',()=>{
  const draw=row.replace('kind=2','kind=0').replace('30,17,1','3060,2,0')
  assert.equal(decode(draw).rectanglesPerInstance,null)
  assert.equal(decode(draw.replace('None','ExpandTriangles')).rectanglesPerInstance,510)
  assert.equal(decode(draw.replace('None','GeometryShader')).rectanglesPerInstance,1020)
})
