// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {measure} from '../../scripts/arc-pairs.mjs'

const ids=['512416d975ace48b','5b6eed17c131f881','4a05640ec16718ad']
const event=(time,text)=>new Date(time).toISOString()+' INFO larp_gpu: Arc '+text+'\n'
const block=(b,n)=>event(b*1000,'uploads frames='+n+' heap=30 heap_bytes=1048576 objects=1 objects_bytes=100 taken=2 taken_bytes=1024 pieces=3 pieces_bytes=2048 lists=10 signals=7 checked=5 queued_waits=4')+
  event(b*1000,'pairs block='+b+' frames='+n+' skipped=1 heaps=3 mask=1')+
  ids.map(id=>event(b*1000,'pair block='+b+' queue=0 program='+id+' hz=1000000 valid=3 indirect=2 zero=1 invalid=0 ticks=30000 peak=16000')).join('')
const log=block(0,5)+block(1,10)+block(2,20)+block(3,30)
const read=(s,hash=s)=>measure(s,{seconds:3,anchorUTC:new Date(0).toISOString(),reachedEnd:true,
  logSHA256:createHash('sha256').update(hash).digest('hex'),overall:{mean:{dlssfg_ms:0}}})
test('pairs clip both ends, use frame-weighted ticks and keep transfer units separate',()=>{
  const r=read(log)
  assert.deepEqual([r.seconds,r.blocks,r.intervals,r.skipped,r.peakHeaps],[2,2,30,2,3])
  assert.deepEqual(r.series[0],{program:ids[0],q:0,hz:1000000,count:6,indirect:4,zero:2,invalid:0,observedMsPerInterval:2,usPerPair:10000,peakMs:16})
  assert.equal(r.uploads.perInterval.heap,2)
  assert.equal(r.uploads.perInterval.heap_bytes,69905.066667)
})
test('selective sampling separates intentional omissions from dropped pairs and never scales durations up',()=>{
  const sampled=log.replaceAll('mask=1','mask=1 rate=64 withheld=63 recycled=3 pressure=0')
  const r=read(sampled)
  assert.deepEqual([r.recordingStride,r.withheld,r.skipped,r.recycled,r.series[0].observedMsPerInterval],[64,126,2,6,2])
  assert.throws(()=>read(sampled.replace('rate=64','rate=1')))
  assert.throws(()=>read(sampled.replaceAll('rate=64','rate=3')))
  assert.throws(()=>read(sampled.replace('pressure=0','pressure=2')))
})
test('pairs reject mixed logs, incomplete queue data, duplicate programs and invalid clocks',()=>{
  assert.throws(()=>read(log,log+'x'))
  for(const s of [log.replace('pairs block=2','pairs block=3'),log.replaceAll('mask=1','mask=3'),
    log.replaceAll(ids[1],ids[0]),log.replaceAll('hz=1000000','hz=0'),log.replaceAll('peak=16000','peak=5000'),
    log.replaceAll('valid=3','valid=1'),log.replaceAll('queue=0','queue=1'),log.replaceAll('heaps=3','heaps=65')])
    assert.throws(()=>read(s))
})
