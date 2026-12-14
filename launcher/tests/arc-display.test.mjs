// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {displayWindow} from '../../scripts/arc-display.mjs'
const text=[
  '# pid,7',
  '# begin,1000,1000,0,1000',
  'chain,qpc,frame_type,display_ms,until_display_ms,gpu_busy_ms,between_ms,dropped',
  '123,1850,0,100,10,1,100,0',
  '123,1950,0,200,10,1,100,0',
  '123,2050,0,nan,nan,nan,100,1',
  '123,2150,2,300,10,1,100,0',
  '123,2450,2,500,10,1,300,0',
  '123,2950,2,100,10,1,500,0',
  '123,3050,0,100,10,1,100,0',
  '# end,3600,3600,26000000,1000'
].join('\n')
const analyze=t=>displayWindow(t,7,'1970-01-01T00:00:01.000Z',1)
test('PresentMon counts discarded presents and displayed events independently',()=>{
  const r=analyze(text)
  assert.equal(r.presents,4)
  assert.equal(r.dropped,1)
  assert.equal(r.visible,3)
  assert.equal(r.displayedRate,3)
  assert.equal(r.displayMs.p99,500)
  assert.equal(r.low1,2)
  assert.equal(r.gpuBusyMs.n,3)
  assert.equal(r.unclassified,0)
})
test('a delayed display crossing the UTC boundary belongs to the new window',()=>{
  const t=text.replace('1850,0,100,10','1850,0,150,10').replace('1950,0,200,10','1950,0,150,60')
  const r=analyze(t)
  assert.equal(r.visible,4)
  assert.equal(r.unclassified,1)
  assert.equal(r.presents,4)
})
test('rejects incomplete clocks and periods, reorder, ambiguity and unsupported frame types',()=>{
  for(const t of [
    text.replace('pid,7','pid,8'),text.replace('26000000','26110000'),
    text.replace(/# end,.*/,''),
    text.replace(/123,3050.*\n/,''),
    text.replace(/123,2050.*\n/,''),
    text.replace('123,2450','124,2450'),
    text.replace('123,2450','123,2140'),
    text.replace('2450,2,500','2450,2,499'),
    text.replace('2450,2','2450,50'),
    text.replace('2450,2','2450,3'),
    text.replace('2450,2,500','2450,2,nan')])assert.throws(()=>analyze(t))
})
