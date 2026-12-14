// SPDX-License-Identifier: GPL-3.0-or-later
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {analyze,standardize} from '../../scripts/arc-offload.mjs'

const log=[500,1000,1500].map((t,i)=>new Date(t).toISOString()+' INFO arc bcpack: limit=1048576 live=64 ram_hits='+i+' file_hits=1 misses=2 errors=0 file_bytes=0 avoided_bytes='+i*128+' file_ns=0').join('\n')
const p={anchorUTC:new Date(500).toISOString(),seconds:1,reachedEnd:true,overall:{samples:10,mean:{dlssfg_ms:0}},budget:{},logSHA256:createHash('sha256').update(log).digest('hex')}
test('standardization holds reference weights fixed and refuses missing bands',()=>{
  const make=counts=>({...p,budget:{zeroDraws:0},bands:Object.fromEntries(counts.map((samples,i)=>
    [2000*i,{samples,mean:{dt_ms:10+i,draws:2000*i+3,prep_ms:5,thin_wait_ms:1,gpu_wait_ms:1,heapfeed_ms:i/2,pso_wait_ms:0}}]))})
  const a=make([2,2,2,2,2]),b=make([1,1,1,1,6])
  assert.equal(standardize(a,[a,b])[1].dt_ms,12)
  assert.equal(standardize(b,[a,b])[0].dt_ms,13)
  assert.equal(standardize(b,[a,b])[0].heapfeed_ms,1.5)
  assert.equal(standardize(a,[a,b])[1].pso_wait_ms,0)
  for(const bad of [null,undefined,'0',-1,NaN]){
    const c=make([2,2,2,2,2])
    c.bands[0].mean.heapfeed_ms=bad
    assert.throws(()=>standardize(a,[a,c]),/heapfeed_ms/)
  }
  assert.throws(()=>standardize(a,[a,make([0,1,1,1,7])]))
  assert.throws(()=>standardize(a,[a,{...b,budget:{zeroDraws:1}}]))
})
const csv='utc_ms,elapsed_ms,pid,adapter,logical_cpu_0_pct,cpu_process_pct,igcl_gpu_chip_watts,proc_faults,disk_c_reads_s,disk_c_read_ms\n0,0,8,a,0,0,0,1,0,0\n1000,1000,8,a,0,30,20,11,2,7\n2000,2000,8,a,0,70,40,15,6,3'
test('Arc offload clips both edges and weights storage by operations',()=>{
  const x=analyze(p,csv,8,log)
  assert.equal(x.processCpuMsPerInterval,50)
  assert.equal(x.gpuChipJPerInterval,3)
  assert.equal(x.procFaults,7)
  assert.equal(x.c.read.ms,4)
  assert.equal(x.e.read.ops,null)
  assert.equal(x.cache.ram,2)
  assert.equal(x.cache.count,2)
  assert.equal(x.cache.meanFileCheckUs,null)
})
test('Arc offload rejects unrelated sources and incomplete coverage',()=>{
  for(const c of [csv.replace('1000,1000','1000,700'),csv.replace('2000,2000','1200,1200'),csv.replace('8,a','8,b'),csv.replace('8,a','7,a')]){
    assert.throws(()=>analyze(p,c,8,log))
  }
  assert.throws(()=>analyze(p,csv,8,log+'!'))
  assert.equal(analyze(p,csv.replace('30,20','30,'),8,log).gpuChipJPerInterval,null)
})
