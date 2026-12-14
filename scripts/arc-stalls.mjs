// Offline correlation only. The fence snapshot is not a trace of GPU execution.
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'

export function correlateStalls(log) {
  const samples=[], intervals=[], slowBatches=[]
  let runs=0
  for(const line of log.split(/\r?\n/)) {
    if(line.includes('Akito X Arc build build=') && ++runs>1) throw Error('mixed sessions')
    const snapshot=line.includes('Arc: frame stalled, queue sample')
    const batch=line.includes('Arc: slow list batch on submitting thread')
    if(!snapshot && !batch && !line.includes('host: hitch: frame interval exceeded threshold')) continue
    const stamp=line.match(/\b\d{4}-\d\d-\d\dT[\d:.]+Z\b/)?.[0]
    const time=Date.parse(stamp)
    if(!Number.isFinite(time)) throw Error('invalid time')
    if(snapshot) {
      const m=line.match(/frame=(\d+) stalled_ms=(\d+) signalled=\[(\d+), (\d+)\] completed=\[(\d+), (\d+)\] removed=(true|false) lists=(None|Some\(\d+\)) settling=(None|Some\((?:true|false)\))/)
      if(!m) throw Error('invalid queue sample')
      const [,frame,ms,s0,s1,c0,c1,removed,lists,settling]=m
      const done=[c0,c1].map(BigInt), sent=[s0,s1].map(BigInt)
      const lost=done.includes(0xffffffffffffffffn)
      if(lost !== (removed==='true')) throw Error('inconsistent sentinel')
      const state=lost?'removed':done.some((v,i)=>v<sent[i])?'outstanding':
        lists==='Some(0)' && settling==='Some(false)'?'caught_up':'inconclusive'
      samples.push({stamp,time,frame,ms:Number(ms),sent:[s0,s1],done:[c0,c1],lists,settling,state})
    } else {
      const fields=Object.fromEntries([...line.matchAll(/\b([a-z0-9_]+)=(\d+(?:\.\d+)?)(?=\s|$)/g)].map(m=>[m[1],Number(m[2])]))
      if (batch) {
        const {total_us,translate_us,condvar_us,other_us,claims,waits,lists}=fields
        if(![total_us,translate_us,condvar_us,other_us,claims,waits,lists].every(Number.isSafeInteger) ||
          total_us<8000 || total_us!==translate_us+condvar_us+other_us) throw Error('invalid submission timing')
        slowBatches.push({stamp,time,...fields})
        continue
      }
      if(!(fields.dt_ms>0) || fields.dlssfg_ms!==0) throw Error('bad interval or frame generation')
      intervals.push({stamp,time,...fields})
    }
  }
  if(!samples.length && !slowBatches.length) throw Error('no queue samples or slow batches')
  const paired=samples.map(({time,...row})=>{
    // Reject ambiguous endpoints (timestamps truncated to ms) and overlapping
    // intervals. Keep a terminal removal even when there is no next frame.
    const matches=intervals.filter(i=>i.time-time>1 && time-(i.time-i.dt_ms)>1)
    const i=matches.length===1 && row.state!=='removed' ? matches[0]:undefined
    if(!i) return {...row,interval:null}
    const {stamp,dt_ms,draws,thin_wait_ms,prep_ms,gpu_wait_ms,pso_wait_ms}=i
    return {...row,interval:{stamp,dt_ms,draws,thin_wait_ms,prep_ms,gpu_wait_ms,pso_wait_ms}}
  })
  // The submitter may also translate lists, and multiple workers can overlap.
  // Keep raw per-batch durations. Never add them to the frame duration.
  const batches=slowBatches.map(({time,...b})=>{
    const frames=intervals.filter(i=>i.time>=time+1 && i.time-i.dt_ms < time-b.total_us/1000-1)
    return {...b,within:frames.length===1?frames[0].stamp:null}
  })
  return {sha256:createHash('sha256').update(log).digest('hex'),samples:paired,batches}
}
if(process.argv[1] && import.meta.url===pathToFileURL(process.argv[1]).href){
  const [input,output]=process.argv.slice(2)
  const result=correlateStalls(fs.readFileSync(input,'utf8'))
  if(output) fs.writeFileSync(output,JSON.stringify(result,null,2)+'\n',{flag:'wx'})
  console.table(result.samples.map(({frame,ms,state,interval})=>({frame,ms,state,...interval})))
  if(result.batches.length) console.table(result.batches.sort((a,b)=>b.total_us-a.total_us).slice(0,6))
}
